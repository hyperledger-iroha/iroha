//! Atomic route installation behind both unavailable production launch gates.
//!
//! Signed SCCP genesis supplies the original Global identity, committee and empty routes.
//! The fixture does not confer ballot or launch authority.

use super::*;
use crate::{
    smartcontracts::isi::sccp::test_support::{
        authority, sample_pin, signed_mldsa_sccp_chain, signed_sccp_chain,
    },
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_data_model::{
    account::AccountId,
    block::BlockHeader,
    events::{EventBox, data::DataEvent},
    isi::SetParameter,
    parameter::{CustomParameter, Parameter, sccp_operator},
    sccp::{
        deployment::SccpEvmDeploymentV1, events::SccpRevisionActivationChangedV1,
        params::SccpParametersV1, registry::SccpRouteRevisionV1,
    },
};
use iroha_sccp::v1::evm_abi::ConstructorArgsV1;
use mv::storage::StorageReadOnly as _;
use std::num::NonZeroU64;

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;
const CERTIFICATE_ID: [u8; 32] = [0x43; 32];
const EFFECT_HASH: [u8; 32] = [0x45; 32];

fn chain_and_header() -> (CertifiedTestChain, BlockHeader) {
    chain_and_header_with_operator(None)
}

fn chain_and_header_with_operator(
    operator: Option<&AccountId>,
) -> (CertifiedTestChain, BlockHeader) {
    let chain = signed_sccp_chain(NonZeroU64::new(1_000).unwrap(), |config| {
        if let Some(operator) = operator {
            config.genesis_parameters.push(Parameter::Custom(
                sccp_operator::custom_parameter(operator).unwrap(),
            ));
        }
    });
    with_successor_header(chain)
}

/// A signed chain that `foundation` founds. Taira's recipe refuses every genesis whose voters do
/// not use ML-DSA-65.
fn chain_founded_with(
    foundation: Option<CustomParameter>,
    configure: impl FnOnce(&mut TestChainConfig),
) -> CertifiedTestChain {
    let cadence = NonZeroU64::new(1_000).unwrap();
    let votes_with_ml_dsa = foundation.as_ref() == Some(&taira_foundation());
    let select = |config: &mut TestChainConfig| {
        configure(config);
        config
            .genesis_parameters
            .extend(foundation.map(Parameter::Custom));
    };
    if votes_with_ml_dsa {
        signed_mldsa_sccp_chain(cadence, select)
    } else {
        signed_sccp_chain(cadence, select)
    }
}

/// The recipe that Taira signs. It also selects the later light-client versions of this release.
fn taira_foundation() -> CustomParameter {
    crate::runtime::catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1(
    )
    .unwrap()
}

fn with_successor_header(chain: CertifiedTestChain) -> (CertifiedTestChain, BlockHeader) {
    let parent = chain.state().view().native_execution_tip().unwrap();
    let header = BlockHeader::new(
        NonZeroU64::new(parent.height() + 1).unwrap(),
        Some(parent.iroha_hash()),
        None,
        parent.creation_time_ms() + 1_000,
        0,
    );
    (chain, header)
}

fn initialize(stx: &mut StateTransaction<'_, '_>, instance: [u8; 32]) -> SccpRegisterRouteActionV1 {
    assert_eq!(
        store::parameters::get(&*stx.world).as_ref(),
        Some(&SccpParametersV1::taira_default())
    );
    let generation =
        store::committee_generations::get(&*stx.world, &1).expect("registered original committee");
    let constructor = ConstructorArgsV1 {
        taira_network_id: *stx.network_id().as_bytes(),
        consensus_instance: instance,
        network: NETWORK,
        route_revision: 1,
        max_wrapped_supply: 1_000_000_000_000,
        pin: sample_pin(generation),
    };
    let register = SccpRegisterRouteActionV1 {
        network: NETWORK,
        revision: constructor.route_revision,
        deployment: SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
            address: constructor.address(),
            runtime_code_hash: [8; 32],
        }),
        initial_committee: constructor.pin,
        max_wrapped_supply: constructor.max_wrapped_supply,
    };
    registration::validate_available(stx, &register).expect("all native P1-P5 checks pass");
    register
}

fn proposal(
    stx: &StateTransaction<'_, '_>,
    register: &SccpRegisterRouteActionV1,
) -> SccpGovernanceProposalV1 {
    SccpGovernanceProposalV1 {
        network_id: *stx.network_id(),
        base_revisions: vec![(SccpGovernanceSubjectV1::Route(NETWORK), 0).into()],
        actions: vec![SccpGovernanceActionV1::RegisterRoute(*register)],
    }
}

fn casting_open() -> GovernanceAnchorV1 {
    GovernanceAnchorV1 {
        height: 1,
        position: 0,
        timestamp_ms: 1_000,
    }
}

fn sccp_events(events: Vec<EventBox>) -> Vec<SccpEvent> {
    events
        .into_iter()
        .filter_map(|event| match event {
            EventBox::Data(event) => match event.as_ref() {
                DataEvent::Sccp(event) => Some(event.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn registration_installs_the_complete_staged_revision_and_enactment_effects() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let (register, proposal) = {
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        let proposal = proposal(&stx, &register);
        stx.apply();
        (register, proposal)
    };
    block.world.take_external_events();
    let before = store::routes::get(&block.world, &NETWORK).unwrap().clone();
    {
        let mut stx = block.transaction_for_callback_testing();
        super::tests::with_launch_gates((true, true), || {
            enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
        })
        .expect("both launch gates authorize the complete installation");
        stx.apply();
    }
    let mut expected = before;
    expected.revisions.insert(
        register.revision,
        SccpRouteRevisionV1::staged(
            register.revision,
            register.deployment,
            register.initial_committee,
            register.max_wrapped_supply,
            header.height().get(),
        ),
    );
    assert_eq!(store::routes::get(&block.world, &NETWORK), Some(&expected));
    let revision = expected.revisions.get(&1).unwrap();
    assert_eq!(
        revision.forgery_floor,
        register.initial_committee.generation
    );
    assert_eq!(revision.quarantine, None);
    assert_eq!(revision.liability, 0);
    assert_eq!(revision.next_outbound_nonce, 0);
    assert_eq!(revision.next_control_nonce, 1);
    assert!(!revision.destination_frozen);
    assert!(!revision.destination_paused);
    assert!(!revision.ever_activated);
    assert_eq!(
        store::destination_words::get(&block.world, &register.deployment.destination_word()),
        Some(&(NETWORK, register.revision))
    );
    assert_eq!(
        store::governance_revision(&block.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
        1
    );
    assert!(store::control_messages::is_empty(&block.world));
    assert!(store::pending_counts::is_empty(&block.world));
    let proposal_id = ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
        proposal: Box::new(proposal.clone()),
    })
    .fingerprint();
    assert_eq!(
        sccp_events(block.world.take_external_events()),
        vec![
            SccpEvent::RevisionActivationChanged(SccpRevisionActivationChangedV1 {
                network: NETWORK,
                revision: 1,
                from: None,
                to: Some(SccpRouteActivationV1::Staged),
            }),
            SccpEvent::GovernanceEnacted(SccpGovernanceEnactedV1 {
                proposal_id,
                subjects: vec![SccpGovernanceSubjectV1::Route(NETWORK)],
            }),
        ]
    );
}

#[test]
fn registration_rolls_back_every_effect_when_a_later_action_fails() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let (register, mut proposal) = {
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        let proposal = proposal(&stx, &register);
        stx.apply();
        (register, proposal)
    };
    block.world.take_external_events();
    let before = store::routes::get(&block.world, &NETWORK).unwrap().clone();
    proposal.actions.push(SccpGovernanceActionV1::RemoveStaged(
        SccpRouteRevisionActionV1 {
            network: NETWORK,
            revision: 2,
        },
    ));
    {
        let mut stx = block.transaction_for_callback_testing();
        let error = super::tests::with_launch_gates((true, true), || {
            enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
        })
        .expect_err("the second action fails after installation");
        assert!(error.to_string().contains("action 1"), "{error}");
        assert!(
            store::routes::get(&*stx.world, &NETWORK)
                .unwrap()
                .revisions
                .contains_key(&1)
        );
        assert!(store::destination_words::contains(
            &*stx.world,
            &register.deployment.destination_word()
        ));
        // The Parliament effect owner drops the entire child on any failed action.
    }
    assert_eq!(store::routes::get(&block.world, &NETWORK), Some(&before));
    assert!(store::destination_words::is_empty(&block.world));
    assert_eq!(
        store::governance_revision(&block.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
        0
    );
    assert!(block.world.take_external_events().is_empty());
}

#[test]
fn registration_and_earlier_subject_increment_roll_back_when_a_later_counter_overflows() {
    use iroha_data_model::sccp::governance::SccpSetDestinationPausedActionV1;

    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let route_subject = SccpGovernanceSubjectV1::Route(NETWORK);
    let control_subject = SccpGovernanceSubjectV1::RouteControl(NETWORK);
    let (register, mut proposal) = {
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        // Defensive source-state fixture: normal proposal admission's exact-JSON integer
        // bound cannot authorize this head. The effect consumer must still roll back safely.
        store::set_governance_revision(&mut stx, control_subject, u64::MAX);
        let proposal = proposal(&stx, &register);
        stx.apply();
        (register, proposal)
    };
    block.world.take_external_events();
    let before = store::routes::get(&block.world, &NETWORK).unwrap().clone();
    proposal
        .base_revisions
        .push((control_subject, u64::MAX).into());
    proposal
        .actions
        .push(SccpGovernanceActionV1::SetDestinationPaused(
            SccpSetDestinationPausedActionV1 {
                network: NETWORK,
                revision: 2,
                paused: true,
            },
        ));
    {
        let mut stx = block.transaction_for_callback_testing();
        let error = super::tests::with_launch_gates((true, true), || {
            enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
        })
        .expect_err("later subject overflow discards the complete effect transaction");
        assert!(
            error.to_string().contains("subject revision overflows"),
            "{error}"
        );
        assert!(
            store::routes::get(&*stx.world, &NETWORK)
                .unwrap()
                .revisions
                .contains_key(&1)
        );
        assert!(store::destination_words::contains(
            &*stx.world,
            &register.deployment.destination_word()
        ));
        assert_eq!(store::governance_revision(&*stx.world, &route_subject), 1);
        assert_eq!(
            store::governance_revision(&*stx.world, &control_subject),
            u64::MAX
        );
    }
    assert_eq!(store::routes::get(&block.world, &NETWORK), Some(&before));
    assert!(store::destination_words::is_empty(&block.world));
    assert_eq!(store::governance_revision(&block.world, &route_subject), 0);
    assert_eq!(
        store::governance_revision(&block.world, &control_subject),
        u64::MAX
    );
    assert!(block.world.take_external_events().is_empty());
}

#[test]
fn reconciliation_review_binds_the_original_pass_evidence_and_ballot() {
    use iroha_data_model::governance::anonymous_ballot::{Digest512, framing::frame_digest};
    let ballot = Digest512::new([7; 64]);
    let evidence = b"test pass replay".as_slice();
    let digest = frame_digest(b"SCCP/RECONCILIATION/v1", &[ballot.as_bytes(), evidence]).unwrap();
    let review = Some((digest, evidence));
    assert!(reviewed_reconciliation(Some(ballot), review));
    assert!(!reviewed_reconciliation(None, review));
    assert!(!reviewed_reconciliation(Some(ballot), None));
    assert!(!reviewed_reconciliation(Some(digest), review));
    assert!(!reviewed_reconciliation(
        Some(ballot),
        Some((digest, b"other"))
    ));
}

#[test]
fn registration_with_real_launch_gates_fails_closed_without_state_or_events() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    assert!(
        !super::super::parliament_iface::parliament_binding_ballot_available(&block.world).unwrap()
    );
    assert!(!sccp_reconciliation_available(&block.world).unwrap());
    let mut stx = block.transaction_for_callback_testing();
    let register = initialize(&mut stx, chain.instance().0);
    let proposal = proposal(&stx, &register);
    let before = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    stx.world.take_external_events();
    let result = enact(
        &mut stx,
        CERTIFICATE_ID,
        EFFECT_HASH,
        casting_open(),
        &proposal,
    );
    assert!(
        result.is_err(),
        "SCCP registration must remain closed while either launch gate is unavailable"
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("launch/reconciliation authority")
    );
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
    assert!(store::destination_words::is_empty(&*stx.world));
    assert_eq!(
        store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
        0
    );
    assert!(stx.world.take_external_events().is_empty());
}

#[test]
fn registration_requires_both_launch_gates_even_after_native_preconditions() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    let register = initialize(&mut stx, chain.instance().0);
    let proposal = proposal(&stx, &register);
    let before = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    stx.world.take_external_events();
    for gates in [(true, false), (false, true)] {
        let result = super::tests::with_launch_gates(gates, || {
            enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
        });
        assert!(
            result.is_err(),
            "SCCP registration must require both launch gates after native preconditions pass"
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("launch/reconciliation authority")
        );
        assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
        assert!(store::destination_words::is_empty(&*stx.world));
        assert_eq!(
            store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
            0
        );
        assert!(stx.world.take_external_events().is_empty());
    }
}

#[test]
fn registration_rechecks_the_independent_service_bound_before_any_write() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    let register = initialize(&mut stx, chain.instance().0);
    let proposal = proposal(&stx, &register);
    let before = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    let hold = SccpParametersV1::taira_default().fast_pause_hold_ms;
    stx.world.take_external_events();
    for latency in [None, Some(0), Some(hold + 1), Some(u64::MAX)] {
        let error = super::tests::with_launch_inputs((true, true, latency), || {
            enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
        })
        .expect_err("two available predicates cannot supply an attempt bound");
        assert!(error.to_string().contains("attempt latency"), "{error}");
        assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
        assert!(store::destination_words::is_empty(&*stx.world));
        assert_eq!(
            store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
            0
        );
        assert!(stx.world.take_external_events().is_empty());
    }
}

fn propose(
    proposal: &SccpGovernanceProposalV1,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    use crate::smartcontracts::Execute as _;
    iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
        proposal: proposal.clone(),
    }
    .execute(authority, stx)
}

#[test]
fn only_the_genesis_operator_bypasses_the_parliament() {
    use iroha_executor_data_model::permission::sccp::CanProposeSccpRouteGovernance;
    let (chain, header) = chain_and_header_with_operator(Some(&authority(9)));
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    let register = initialize(&mut stx, chain.instance().0);
    let proposal = proposal(&stx, &register);
    let before = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    stx.world.take_external_events();
    // A proposer who is not the operator keeps today's path and its ballot gate.
    let proposer = authority(8);
    stx.world
        .add_account_permission(&proposer, CanProposeSccpRouteGovernance.into());
    let error = propose(&proposal, &proposer, &mut stx).expect_err("the Parliament is unavailable");
    assert!(
        error.to_string().contains("ParliamentBallotUnavailable"),
        "{error}"
    );
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
    assert!(store::destination_words::is_empty(&*stx.world));
    assert_eq!(
        store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
        0
    );
    assert!(stx.world.take_external_events().is_empty());
    assert!(is_test_network_operator(&stx, &authority(9)).unwrap());
    assert!(!is_test_network_operator(&stx, &proposer).unwrap());
}

#[test]
fn the_operator_registers_a_route_while_the_launch_gates_stay_closed() {
    let (chain, header) = chain_and_header_with_operator(Some(&authority(9)));
    let mut block = chain.state().block(header);
    assert!(
        !super::super::parliament_iface::parliament_binding_ballot_available(&block.world).unwrap()
    );
    assert!(!sccp_reconciliation_available(&block.world).unwrap());
    let operator = authority(9);
    let (register, proposal) = {
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        let proposal = proposal(&stx, &register);
        stx.apply();
        (register, proposal)
    };
    block.world.take_external_events();
    {
        let mut stx = block.transaction_for_callback_testing();
        propose(&proposal, &operator, &mut stx)
            .expect("the operator installs the route without the Parliament launch gate");
        assert!(
            stx.world
                .governance_proposals
                .get(&proposal_fingerprint(&proposal))
                .is_none(),
            "no Parliament proposal is recorded"
        );
        stx.apply();
    }
    let route = store::routes::get(&block.world, &NETWORK).unwrap();
    assert_eq!(
        route.revisions.get(&register.revision),
        Some(&SccpRouteRevisionV1::staged(
            register.revision,
            register.deployment,
            register.initial_committee,
            register.max_wrapped_supply,
            header.height().get(),
        ))
    );
    assert_eq!(
        store::destination_words::get(&block.world, &register.deployment.destination_word()),
        Some(&(NETWORK, register.revision))
    );
    assert_eq!(
        store::governance_revision(&block.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
        1
    );
    let events = sccp_events(block.world.take_external_events());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SccpEvent::GovernanceEnacted(_))),
        "{events:?}"
    );
    // The enacted proposal's base revision is now stale, so it can never be replayed.
    let mut stx = block.transaction_for_callback_testing();
    let error = propose(&proposal, &operator, &mut stx).expect_err("a replayed proposal is stale");
    assert!(error.to_string().contains("stale proposal"), "{error}");
}

/// The operator selects light-client profiles and activates revisions, but never a runtime.
/// Only the signed foundation gives a new network the definitions that both need, and the testnets
/// foundations also activate the second version themselves.
#[test]
fn an_operator_needs_the_signed_foundation_to_use_the_second_ton_testnet_profile() {
    use super::super::escrow::{BASELINE_ROUTES, FOUNDATION_ROUTES, TESTNETS_FOUNDATION_ROUTES};
    use crate::runtime::catalog;
    use iroha_data_model::sccp::escrow::sccp_route_escrow_account_id_v1;
    use iroha_data_model::sccp::governance::SccpActivateLightClientProfileActionV1;
    use iroha_sccp::light_client::profile::SccpLcProfileCatalogV1;
    let operator = authority(9);
    let network = SccpNetworkV1::TonTestnet;
    let profile_hash = SccpLcProfileCatalogV1::compiled()
        .profile_hash(network, 2)
        .unwrap();
    // Pin the registration order separately from the sorted route table.
    assert_eq!(BASELINE_ROUTES.map(SccpNetworkV1::domain_id), [1, 2, 4, 6]);
    assert_eq!(
        FOUNDATION_ROUTES.map(SccpNetworkV1::domain_id),
        [1, 2, 4, 6, 7]
    );
    assert_eq!(
        TESTNETS_FOUNDATION_ROUTES.map(SccpNetworkV1::domain_id),
        [1, 2, 4, 6, 7, 8, 9]
    );
    for (foundation, routes) in [
        (None, 4),
        (
            Some(catalog::private_swap_genesis_parameter_v1().unwrap()),
            4,
        ),
        (
            Some(catalog::sorafs_reliability_genesis_parameter_v1().unwrap()),
            4,
        ),
        (
            Some(catalog::citizen_referenda_genesis_parameter_v1().unwrap()),
            4,
        ),
        (
            Some(catalog::npos_election_genesis_parameter_v1().unwrap()),
            4,
        ),
        (
            Some(catalog::commission_only_genesis_parameter().unwrap()),
            4,
        ),
        (Some(catalog::sccp_genesis_parameter_v1().unwrap()), 5),
        (
            Some(catalog::sccp_citizen_referenda_genesis_parameter_v1().unwrap()),
            5,
        ),
        (
            Some(catalog::sccp_testnets_genesis_parameter_v1().unwrap()),
            7,
        ),
        (
            Some(catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1().unwrap()),
            7,
        ),
        (
            Some(catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap()),
            7,
        ),
        (
            Some(catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap()),
            7,
        ),
        (
            Some(
                catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
                    .unwrap(),
            ),
            7,
        ),
        (Some(taira_foundation()), 7),
    ] {
        let founded = routes > 4;
        let chain = chain_founded_with(foundation, |config| {
            config.genesis_parameters.push(Parameter::Custom(
                sccp_operator::custom_parameter(&operator).unwrap(),
            ));
        });
        let (chain, header) = with_successor_header(chain);
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        assert_eq!(
            super::super::risk::require_selected(&*stx.world).is_ok(),
            founded
        );
        // Every signed chain has an operator. Only the recipes that include SCCP authorize
        // the KUSD registration, and only the testnets recipes those of Solana and Sepolia.
        let kusd = SccpNetworkV1::TonTestnetKusd;
        let solana = SccpNetworkV1::SolanaTestnet;
        let escrow = super::super::escrow::escrow_account(stx.network_id(), kusd).unwrap();
        assert_eq!(store::routes::len(&*stx.world), routes);
        for (index, (profile, route_id, asset)) in [
            (SccpNetworkV1::EthereumMainnet, "taira_eth_xor", "xor"),
            (SccpNetworkV1::BscMainnet, "taira_bsc_xor", "xor"),
            (SccpNetworkV1::TonMainnet, "taira_ton_xor", "xor"),
            (SccpNetworkV1::TonTestnet, "taira_ton_testnet_xor", "xor"),
            (kusd, "taira_ton_testnet_kusd", "kusd"),
            (solana, "taira_solana_testnet_xor", "xor"),
            (
                SccpNetworkV1::EthereumSepolia,
                "taira_eth_sepolia_xor",
                "xor",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let expected = sccp_route_escrow_account_id_v1(stx.network_id(), route_id, asset);
            let selected = index < routes;
            assert_eq!(stx.world.account(&expected).is_ok(), selected);
            let route = store::routes::get(&*stx.world, &profile);
            assert_eq!(route.is_some(), selected);
            if let Some(route) = route {
                assert_eq!(route.network, profile);
                assert_eq!(route.route_id, route_id);
                assert_eq!(route.escrow, expected);
                assert_eq!(route.stranded, 0);
                assert!(route.revisions.is_empty());
            }
        }
        assert_eq!(stx.world.account(&escrow).is_ok(), founded);
        assert_eq!(
            store::routes::get(&*stx.world, &kusd).map(|route| &route.escrow),
            founded.then_some(&escrow)
        );
        let starts_with_second = routes == TESTNETS_FOUNDATION_ROUTES.len();
        assert_eq!(
            store::light_client_profiles::get(&*stx.world, &(network, 2)).is_some(),
            starts_with_second
        );
        let proposal = SccpGovernanceProposalV1 {
            network_id: *stx.network_id(),
            base_revisions: vec![(SccpGovernanceSubjectV1::LightClient(network), 0).into()],
            actions: vec![SccpGovernanceActionV1::ActivateLightClientProfile(
                SccpActivateLightClientProfileActionV1 {
                    network,
                    version: 2,
                    profile_hash,
                },
            )],
        };
        let result = propose(&proposal, &operator, &mut stx);
        let activation = store::light_client_profiles::get(&*stx.world, &(network, 2));
        if starts_with_second {
            let error = result
                .expect_err("the genesis activated this version")
                .to_string();
            assert!(error.contains("does not exceed"), "{error}");
        } else if founded {
            result.expect("the founding selection holds the exact verifier");
            assert_eq!(activation.unwrap().profile_hash, profile_hash);
        } else {
            let error = result.expect_err("no selected verifier");
            assert!(
                error.to_string().contains("runtime selection lacks"),
                "{error}"
            );
            assert!(activation.is_none());
        }
    }
}

/// A network of the testnets foundations runs one fixed verifier of every chain from the block
/// after its genesis on, without an action of the operator. Neither the later versions that its
/// genesis selects nor those that a later release appends change what a replay writes.
#[test]
fn a_testnets_foundation_starts_under_its_fixed_versions() {
    use super::super::light_clients::{
        active_profiles_at, admission_profiles, ensure_profiles_compiled, record_founding_versions,
    };
    use crate::runtime::catalog;
    use crate::smartcontracts::isi::sccp::test_support::select_verifier;
    use iroha_data_model::sccp::light_client::SccpLcProfileActivationV1;
    use iroha_sccp::light_client::profile::{
        ETHEREUM_MAINNET_V2, GENESIS_PROFILES, SCCP_LC_PROFILE_NETWORKS_V1, SOLANA_TESTNET,
        SOLANA_TESTNET_VERSIONS, SccpLcProfileCatalogV1, SccpLcProfileRefV1, TON_TESTNET_V2,
        TON_TESTNET_V3, TON_TESTNET_VERSIONS,
    };

    let compiled = SccpLcProfileCatalogV1::compiled();
    let founded = [SccpNetworkV1::EthereumMainnet, SccpNetworkV1::TonTestnet].map(|network| {
        let activation = SccpLcProfileActivationV1 {
            profile_hash: compiled.profile_hash(network, 2).unwrap(),
            activation_height: 2,
            proposal_id: [0; 32],
        };
        ((network, 2), activation)
    });
    // A later release that compiles one more version for TON testnet and for Solana testnet.
    let mut ton_testnet = TON_TESTNET_VERSIONS.to_vec();
    ton_testnet.push(TON_TESTNET_V3.with_supported_until_ms(u64::MAX - 1));
    let mut solana_testnet = SOLANA_TESTNET_VERSIONS.to_vec();
    solana_testnet.push(SOLANA_TESTNET.with_supported_until_ms(u64::MAX - 1));
    let later = SccpLcProfileCatalogV1 {
        ton_testnet: &ton_testnet,
        solana_testnet: &solana_testnet,
        ..compiled
    };
    for foundation in [
        catalog::sccp_testnets_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1().unwrap(),
        taira_foundation(),
    ] {
        let chain = chain_founded_with(Some(foundation), |_| {});
        let (chain, header) = with_successor_header(chain);
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        let rows = |stx: &StateTransaction<'_, '_>| {
            store::light_client_profiles::iter(&*stx.world)
                .map(|(key, activation)| (*key, *activation))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&stx), founded);
        // The header of block 1 committed to version 1. Every later block runs the fixed one.
        assert_eq!(
            active_profiles_at(&*stx.world, 1, &compiled),
            compiled.genesis()
        );
        assert_eq!(ensure_profiles_compiled(&*stx.world, 2), Ok(()));
        assert_eq!(
            admission_profiles(&*stx.world, 2).unwrap(),
            GENESIS_PROFILES
                .with_ton(TON_TESTNET_V2)
                .with_ethereum(ETHEREUM_MAINNET_V2)
        );
        let versions = |rows: Vec<((SccpNetworkV1, u32), SccpLcProfileActivationV1)>| {
            rows.into_iter()
                .map(|(key, activation)| (key, activation.profile_hash))
                .collect::<Vec<_>>()
        };
        // Repeat the founding of a genesis that selects every later version of `release` too.
        for release in [compiled, later] {
            for network in SCCP_LC_PROFILE_NETWORKS_V1 {
                for version in 2..=release.latest_version(network) {
                    let profile = SccpLcProfileRefV1 {
                        version,
                        profile_hash: release.profile_hash(network, version).unwrap(),
                    };
                    let selection = stx.world.runtime_selection();
                    if !catalog::sccp::selected(selection, network, profile) {
                        select_verifier(&mut stx, network, profile);
                    }
                }
            }
            for ((network, version), _) in founded {
                store::light_client_profiles::remove(&mut stx, (network, version)).unwrap();
            }
            assert!(rows(&stx).is_empty());
            record_founding_versions(&mut stx, &release).unwrap();
            assert_eq!(versions(rows(&stx)), versions(founded.to_vec()));
        }
    }
}

/// Taira's foundation selects versions beyond the one that it starts under. Such a version
/// sleeps: every rule reads the active one until the operator, and nobody else, wakes it.
#[test]
fn a_selected_later_version_proves_nothing_until_the_operator_wakes_it() {
    use super::super::{
        light_clients::{active_profiles_at, admission_profiles, is_usable},
        read::{compiled_profiles, light_client_profiles},
    };
    use crate::runtime::catalog;
    use iroha_data_model::sccp::{
        governance::SccpActivateLightClientProfileActionV1,
        light_client::{SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1, SccpLightClientV1},
    };
    use iroha_executor_data_model::permission::sccp::CanProposeSccpRouteGovernance;
    use iroha_sccp::light_client::{
        profile::{SCCP_LC_PROFILE_NETWORKS_V1, SccpLcProfileCatalogV1, SccpLcProfileRefV1},
        state::state_hash,
    };

    let operator = authority(9);
    let stranger = authority(8);
    let compiled = SccpLcProfileCatalogV1::compiled();
    let chain = chain_founded_with(Some(taira_foundation()), |config| {
        config.genesis_parameters.push(Parameter::Custom(
            sccp_operator::custom_parameter(&operator).unwrap(),
        ));
    });
    let (chain, header) = with_successor_header(chain);
    let height = header.height().get();
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    stx.world
        .add_account_permission(&stranger, CanProposeSccpRouteGovernance.into());

    for (network, awake) in [
        (SccpNetworkV1::SolanaTestnet, 1),
        (SccpNetworkV1::TonTestnet, 2),
        (SccpNetworkV1::EthereumSepolia, 1),
    ] {
        let profile = |version| SccpLcProfileRefV1 {
            version,
            profile_hash: compiled.profile_hash(network, version).unwrap(),
        };
        let end = |version| {
            compiled
                .resolve(&compiled.genesis().with(network, profile(version)))
                .unwrap()
                .supported_until_ms(network)
                .unwrap()
        };
        let newest = compiled.latest_version(network);
        assert!(newest > awake);
        for version in awake + 1..=newest {
            assert!(end(version) > end(version - 1));
            assert!(catalog::sccp::selected(
                stx.world.runtime_selection(),
                network,
                profile(version)
            ));
        }
        // The version, its end and whether a client works just before and from the end of the
        // version that the network starts under.
        let observed = |stx: &StateTransaction<'_, '_>, height| {
            let world = &*stx.world;
            let version = active_profiles_at(world, height, &compiled)
                .get(network)
                .unwrap()
                .version;
            let profiles = admission_profiles(world, height).unwrap();
            let usable = [end(awake) - 1, end(awake)]
                .map(|now| is_usable(world, &profiles, SccpNetworkV1::SolanaTestnet, now));
            (
                version,
                profiles.supported_until_ms(network).unwrap(),
                usable,
            )
        };
        let mut client = SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(SccpNetworkV1::SolanaTestnet).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 1,
                latest_finalized: SccpLcPointV1 {
                    source_height: 1,
                    block_hash: [1; 32],
                    source_time_ms: end(awake) - 1,
                },
                last_progress_taira_ms: end(awake) - 1,
            },
            frozen: None,
            state_hash: [0; 32],
        };
        client.state_hash = state_hash(&client.params, &client.head, None);
        store::light_clients::insert(&mut stx, SccpNetworkV1::SolanaTestnet, client).unwrap();

        let solana = network == SccpNetworkV1::SolanaTestnet;
        let asleep = observed(&stx, height + 1);
        assert_eq!((asleep.0, asleep.1), (awake, end(awake)));
        assert_eq!(observed(&stx, height + 1_000_000), asleep);
        if solana {
            assert_eq!(
                asleep.2,
                [true, false],
                "the older version works until its end"
            );
        }

        let next = awake + 1;
        let wake = SccpGovernanceProposalV1 {
            network_id: *stx.network_id(),
            base_revisions: vec![(SccpGovernanceSubjectV1::LightClient(network), 0).into()],
            actions: vec![SccpGovernanceActionV1::ActivateLightClientProfile(
                SccpActivateLightClientProfileActionV1 {
                    network,
                    version: next,
                    profile_hash: profile(next).profile_hash,
                },
            )],
        };
        propose(&wake, &stranger, &mut stx).expect_err("only the operator wakes a version");
        assert!(!store::light_client_profiles::contains(
            &*stx.world,
            &(network, next)
        ));
        assert_eq!(observed(&stx, height + 1), asleep);

        propose(&wake, &operator, &mut stx).expect("the genesis selected this version");
        assert_eq!(observed(&stx, height), (awake, end(awake), asleep.2));
        let woken = observed(&stx, height + 1);
        assert_eq!((woken.0, woken.1), (next, end(next)));
        if solana {
            assert_eq!(woken.2, [true, true]);
        }

        // Both lists of the capabilities keep one row for each network. One shows the version
        // that is awake, the other the newest version of this release.
        let active = light_client_profiles(&*stx.world, height + 1);
        let release = compiled_profiles();
        for (rows, until) in [
            (
                active
                    .iter()
                    .map(|row| (row.network, row.supported_until_ms))
                    .collect::<Vec<_>>(),
                end(next),
            ),
            (
                release
                    .iter()
                    .map(|row| (row.network, row.supported_until_ms))
                    .collect(),
                end(newest),
            ),
        ] {
            assert_eq!(rows.len(), SCCP_LC_PROFILE_NETWORKS_V1.len());
            for listed in SCCP_LC_PROFILE_NETWORKS_V1 {
                assert_eq!(rows.iter().filter(|row| row.0 == listed).count(), 1);
            }
            assert!(rows.contains(&(network, Some(until))));
        }
    }
}

/// The owner's rule for every network: one transfer carries at most 1,000 XOR or 1,000 KUSD until
/// the Parliament or a test operator decides otherwise. The founding needs no action for it.
#[test]
fn every_route_of_a_founded_network_starts_with_a_limit_of_one_thousand_units() {
    use crate::runtime::catalog::{
        SccpRouteInventory, release_catalog, single_rebind::threshold_poll_owner,
    };

    const ONE_THOUSAND: u128 = 1_000 * 1_000_000_000;
    let catalog = release_catalog().unwrap();
    let mut founded = 0;
    for foundation in catalog.global_foundations() {
        let inventory = catalog.sccp_route_inventory(&foundation.selection).unwrap();
        if inventory == SccpRouteInventory::Baseline {
            continue;
        }
        founded += 1;
        let cadence = NonZeroU64::new(1_000).unwrap();
        let select = |config: &mut TestChainConfig| {
            config
                .genesis_parameters
                .push(Parameter::Custom(foundation.parameter.clone()));
        };
        // The threshold polls of a foundation need the votes and credentials that it founds with.
        let chain = if threshold_poll_owner(&foundation.selection).unwrap() {
            signed_mldsa_sccp_chain(cadence, select)
        } else {
            signed_sccp_chain(cadence, select)
        };
        let view = chain.state().view();
        let shown = super::super::transfer_limit::in_force(view.world()).unwrap();
        let limit = |network: SccpNetworkV1| {
            shown
                .iter()
                .find(|row| row.network == network)
                .unwrap_or_else(|| panic!("no limit for {}", network.profile_key()))
                .max_amount
        };
        assert_eq!(limit(SccpNetworkV1::TonTestnet), Some(ONE_THOUSAND));
        assert_eq!(limit(SccpNetworkV1::TonTestnetKusd), Some(ONE_THOUSAND));
        assert_eq!(shown.len(), store::routes::iter(view.world()).count());
        assert!(
            shown.iter().all(|row| row.max_amount == Some(ONE_THOUSAND)),
            "{inventory:?}: {shown:?}"
        );
    }
    assert!(founded > 0, "a release that founds SCCP networks");
}

/// The KUSD route needs no launch gate from its operator, but it needs its asset: the signed SCCP
/// foundation creates the route on every network that selects it, and only some define KUSD.
#[test]
fn the_operator_registers_the_kusd_route_only_where_its_asset_is_defined() {
    use iroha_data_model::{
        asset::{AssetBalancePolicy, AssetDefinition},
        isi::Register,
        sccp::deployment::SccpTonDeploymentV1,
    };
    use iroha_sccp::v1::ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id};

    let kusd = SccpNetworkV1::TonTestnetKusd;
    let operator = authority(9);
    for defined in [false, true] {
        let chain = signed_sccp_chain(NonZeroU64::new(1_000).unwrap(), |config| {
            config.genesis_parameters.push(Parameter::Custom(
                sccp_operator::custom_parameter(&operator).unwrap(),
            ));
            config.genesis_parameters.push(Parameter::Custom(
                crate::runtime::catalog::sccp_genesis_parameter_v1().unwrap(),
            ));
            if defined {
                config.genesis_instructions.push(
                    Register::asset_definition(AssetDefinition::numeric(
                        escrow::route_asset(kusd).unwrap(),
                        "KUSD".to_owned(),
                        AssetBalancePolicy::Global,
                        None,
                    ))
                    .into(),
                );
            }
        });
        let (chain, header) = with_successor_header(chain);
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        let generation = store::committee_generations::get(&*stx.world, &1)
            .expect("registered original committee");
        let [minter_code, wallet_code, bucket_code] = locked_code_refs();
        let init = TonMinterInitV1 {
            network: kusd,
            taira_network_id: *stx.network_id().as_bytes(),
            consensus_instance: chain.instance().0,
            route_revision: 1,
            max_supply: 1_000_000_000_000,
            pin: sample_pin(generation),
            keys: generation.keys.clone(),
            wallet_code,
            bucket_code,
        };
        let register = SccpRegisterRouteActionV1 {
            network: kusd,
            revision: init.route_revision,
            deployment: SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                master_account: minter_account_id(&init, minter_code).unwrap(),
                minter_code,
                wallet_code,
                bucket_code,
            }),
            initial_committee: init.pin,
            max_wrapped_supply: init.max_supply,
        };
        registration::validate_available(&stx, &register).expect("all native P1-P5 checks pass");
        let subject = SccpGovernanceSubjectV1::Route(kusd);
        let proposal = SccpGovernanceProposalV1 {
            network_id: *stx.network_id(),
            base_revisions: vec![(subject, 0).into()],
            actions: vec![SccpGovernanceActionV1::RegisterRoute(register)],
        };
        let before = store::routes::get(&*stx.world, &kusd).unwrap().clone();
        let result = propose(&proposal, &operator, &mut stx);
        let route = store::routes::get(&*stx.world, &kusd).unwrap();
        if defined {
            result.expect("the network defines the asset of the route");
            assert_eq!(
                route.revisions.get(&1).map(|revision| revision.activation),
                Some(SccpRouteActivationV1::Staged)
            );
        } else {
            result.expect_err("nothing backs the route");
            assert_eq!(*route, before);
            assert!(!store::destination_words::contains(
                &*stx.world,
                &register.deployment.destination_word()
            ));
        }
    }
}

#[test]
fn parliament_enactment_still_requires_the_launch_gates_after_an_operator_exists() {
    let (chain, header) = chain_and_header_with_operator(Some(&authority(9)));
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    let register = initialize(&mut stx, chain.instance().0);
    let proposal = proposal(&stx, &register);
    let result = enact(
        &mut stx,
        CERTIFICATE_ID,
        EFFECT_HASH,
        casting_open(),
        &proposal,
    );
    assert!(
        result
            .expect_err("a Parliament certificate cannot borrow the operator exemption")
            .to_string()
            .contains("launch/reconciliation authority")
    );
    assert!(store::destination_words::is_empty(&*stx.world));
}

#[test]
fn genesis_selection_alone_does_not_activate_the_sccp_operator() {
    let operator = authority(9);
    let original = sccp_operator::custom_parameter(&operator).unwrap();
    for selected in [None, Some(&operator)] {
        // This signed Global genesis deliberately omits the SCCP initialization instruction.
        // Exercise the operator slot independently of SCCP initialization.
        let mut config = TestChainConfig::new(World::new(), 1_000);
        if selected.is_some() {
            config
                .genesis_parameters
                .push(Parameter::Custom(original.clone()));
        }
        let (chain, header) = with_successor_header(CertifiedTestChain::start(config).unwrap());
        let mut block = chain.state().block(header);
        let stx = block.transaction_for_callback_testing();
        assert!(store::parameters::get(&*stx.world).is_none());
        assert_eq!(
            stx.world
                .parameters
                .get()
                .custom()
                .get(sccp_operator::parameter_id()),
            selected.map(|_| &original)
        );
        assert!(!is_test_network_operator(&stx, &operator).unwrap());
    }
}

#[test]
fn set_parameter_cannot_add_replace_repeat_or_clear_the_operator_after_genesis() {
    use crate::smartcontracts::Execute as _;
    use iroha_primitives::json::Json;

    let operator = authority(9);
    let original = sccp_operator::custom_parameter(&operator).unwrap();
    let other = sccp_operator::custom_parameter(&authority(8)).unwrap();
    let null = CustomParameter::new(
        sccp_operator::parameter_id().clone(),
        "null".parse::<Json>().unwrap(),
    );
    for selected in [None, Some(&operator)] {
        let (chain, header) = chain_and_header_with_operator(selected);
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        assert_eq!(
            store::parameters::get(&*stx.world).as_ref(),
            Some(&SccpParametersV1::taira_default())
        );
        assert_eq!(
            is_test_network_operator(&stx, &operator).unwrap(),
            selected.is_some()
        );
        for candidate in [&original, &other, &null] {
            let error = SetParameter::new(Parameter::Custom(candidate.clone()))
                .execute(&operator, &mut stx)
                .expect_err("every post-genesis write to the slot must fail");
            assert!(
                error
                    .to_string()
                    .contains("only be set once in authenticated Global genesis"),
                "{error}"
            );
            assert_eq!(
                stx.world
                    .parameters
                    .get()
                    .custom()
                    .get(sccp_operator::parameter_id()),
                selected.map(|_| &original)
            );
            assert_eq!(
                is_test_network_operator(&stx, &operator).unwrap(),
                selected.is_some()
            );
        }
    }
}

#[test]
fn genesis_header_without_authenticated_source_cannot_seat_the_operator() {
    use crate::smartcontracts::Execute as _;
    use crate::smartcontracts::isi::sccp::test_support::{blank_state, header};

    let state = blank_state();
    let mut block = state.block(header(1));
    let mut stx = block.transaction();
    let operator = authority(9);
    let parameter = sccp_operator::custom_parameter(&operator).unwrap();
    let error = SetParameter::new(Parameter::Custom(parameter))
        .execute(&operator, &mut stx)
        .expect_err("a height-one overlay has no signed genesis authority");
    assert!(
        error
            .to_string()
            .contains("only be set once in authenticated Global genesis"),
        "{error}"
    );
    assert!(
        !stx.world
            .parameters
            .get()
            .custom()
            .contains_key(sccp_operator::parameter_id())
    );
}

#[test]
fn operator_account_accepts_a_gost_controller_and_keeps_a_malformed_parameter_invalid() {
    let bytes = hex::decode(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/account/gost256a_public_key.hex",
        ))
        .trim(),
    )
    .unwrap();
    let algorithm = iroha_crypto::Algorithm::Gost3410_2012_256ParamSetA;
    let owner = AccountId::from_id_bytes(
        iroha_data_model::account::AccountIdBytes::single_key(algorithm, &bytes).unwrap(),
    );
    #[cfg(feature = "gost")]
    assert_eq!(
        owner,
        AccountId::new(
            iroha_crypto::PublicKey::from_bytes_for_decode(algorithm, &bytes)
                .expect("this Core build includes the GOST parser")
        )
    );
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let stx = block.transaction_for_callback_testing();
    let parameter = sccp_operator::custom_parameter(&owner).unwrap();
    assert_eq!(operator_account(&stx, &parameter).unwrap(), owner);
    let malformed = CustomParameter::new(
        sccp_operator::parameter_id().clone(),
        "null".parse::<iroha_primitives::json::Json>().unwrap(),
    );
    assert!(operator_account(&stx, &malformed).is_err());
    assert!(stx.borrow_execution_deferral().is_none());
}
