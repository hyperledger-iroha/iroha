//! Atomic route installation behind both unavailable production launch gates.
//!
//! Signed SCCP genesis supplies the original Global identity, committee and empty routes.
//! The fixture does not confer ballot or launch authority.

use super::*;
use crate::{
    smartcontracts::isi::sccp::test_support::{authority, sample_pin, signed_sccp_chain},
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
/// Only the signed foundation gives a new network the definitions that both need.
#[test]
fn an_operator_needs_the_signed_foundation_to_use_the_second_ton_testnet_profile() {
    use super::super::escrow::{BASELINE_ROUTES, FOUNDATION_ROUTES};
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
    for (foundation, founded) in [
        (None, false),
        (
            Some(catalog::private_swap_genesis_parameter_v1().unwrap()),
            false,
        ),
        (
            Some(catalog::sorafs_reliability_genesis_parameter_v1().unwrap()),
            false,
        ),
        (
            Some(catalog::citizen_referenda_genesis_parameter_v1().unwrap()),
            false,
        ),
        (
            Some(catalog::npos_election_genesis_parameter_v1().unwrap()),
            false,
        ),
        (
            Some(catalog::commission_only_genesis_parameter().unwrap()),
            false,
        ),
        (Some(catalog::sccp_genesis_parameter_v1().unwrap()), true),
        (
            Some(catalog::sccp_citizen_referenda_genesis_parameter_v1().unwrap()),
            true,
        ),
        (
            Some(catalog::sccp_solana_genesis_parameter_v1().unwrap()),
            true,
        ),
        (
            Some(catalog::sccp_solana_citizen_referenda_genesis_parameter_v1().unwrap()),
            true,
        ),
        (Some(catalog::taira_genesis_parameter_v1().unwrap()), true),
    ] {
        let chain = signed_sccp_chain(NonZeroU64::new(1_000).unwrap(), |config| {
            config.genesis_parameters.push(Parameter::Custom(
                sccp_operator::custom_parameter(&operator).unwrap(),
            ));
            config
                .genesis_parameters
                .extend(foundation.map(Parameter::Custom));
        });
        let (chain, header) = with_successor_header(chain);
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        assert_eq!(
            super::super::risk::require_selected(&*stx.world).is_ok(),
            founded
        );
        // Every signed chain has an operator. Only the recipes that include SCCP
        // authorize a fifth registration and its corresponding empty route.
        let kusd = SccpNetworkV1::TonTestnetKusd;
        let escrow = super::super::escrow::escrow_account(stx.network_id(), kusd).unwrap();
        assert_eq!(store::routes::len(&*stx.world), if founded { 5 } else { 4 });
        for (profile, route_id, asset) in [
            (SccpNetworkV1::EthereumMainnet, "taira_eth_xor", "xor"),
            (SccpNetworkV1::BscMainnet, "taira_bsc_xor", "xor"),
            (SccpNetworkV1::TonMainnet, "taira_ton_xor", "xor"),
            (SccpNetworkV1::TonTestnet, "taira_ton_testnet_xor", "xor"),
            (kusd, "taira_ton_testnet_kusd", "kusd"),
        ] {
            let expected = sccp_route_escrow_account_id_v1(stx.network_id(), route_id, asset);
            let selected = profile != kusd || founded;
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
        if founded {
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
