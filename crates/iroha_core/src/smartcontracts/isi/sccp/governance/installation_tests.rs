//! Atomic route installation behind both unavailable production launch gates.
//!
//! A genuine committed Global tip supplies the chain identity. Explicit retained committee
//! fixture data exercises registration consumers without claiming ballot or launch authority.

use super::*;
use crate::{
    smartcontracts::isi::sccp::test_support::{
        authority, install_generation, sample_generation_at, sample_pin,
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
        generation::SccpGenerationMemberV1, params::SccpParametersV1,
        registry::SccpRouteRevisionV1,
    },
};
use iroha_model_base::topology::LaneId;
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
    let mut config = TestChainConfig::new(World::new(), 1_000);
    if let Some(operator) = operator {
        config.genesis_parameters.push(Parameter::Custom(
            sccp_operator::custom_parameter(operator).unwrap(),
        ));
    }
    let chain = CertifiedTestChain::start(config).expect("genuine committed Global parent");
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
    store::parameters::set(stx, Some(SccpParametersV1::taira_default()));
    escrow::create_route_escrows(stx).expect("empty route escrows");
    let mut generation = sample_generation_at(1, 1);
    generation.members = (1..=4)
        .map(|seed| {
            Some(SccpGenerationMemberV1 {
                lane_id: LaneId::new(0),
                validator: authority(seed),
                activation_height: 1,
            })
        })
        .collect();
    install_generation(stx, 1, &(generation)).expect("retained resolved committee fixture");
    store::committee_current::set(stx, 1);
    let constructor = ConstructorArgsV1 {
        taira_network_id: *stx.network_id().as_bytes(),
        consensus_instance: instance,
        network: NETWORK,
        route_revision: 1,
        max_wrapped_supply: 1_000_000_000_000,
        pin: sample_pin(&generation),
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
fn registration_with_real_launch_gates_fails_closed_without_state_or_events() {
    let (chain, header) = chain_and_header();
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    assert!(
        !super::super::parliament_iface::parliament_binding_ballot_available(
            &*stx.world,
            &stx.chain_id,
            stx.network_id,
        )
    );
    assert!(!sccp_reconciliation_available(&*stx.world));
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
        !super::super::parliament_iface::parliament_binding_ballot_available(
            &block.world,
            &block.chain_id,
            block.network_id,
        )
    );
    assert!(!sccp_reconciliation_available(&block.world));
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
        assert!(
            !is_test_network_operator(&stx, &operator).unwrap(),
            "SCCP has not been initialized"
        );
        store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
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

/// A genuine Global chain whose root installs the anonymous Parliament family, as Taira's does
/// once its Parliament activation is retained.
fn parliament_chain_and_header() -> (CertifiedTestChain, BlockHeader) {
    let world = World::new();
    crate::runtime::activate_additions_for_testing(
        &world,
        crate::runtime::catalog::additions::PARLIAMENT_ANONYMOUS.module,
    )
    .expect("activate the anonymous Parliament family");
    let chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000))
        .expect("genuine committed Global parent");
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

mod taira_testnet_parliament {
    //! The Parliament path of an SCCP proposal on the Taira testnet profile: the launch gates
    //! are State reads, a bonded citizen's proposal is recorded, a binding anonymous attempt
    //! admits only its exact record, and the G3 enactment of its certificate registers the
    //! route. Every other network keeps the strict refusal.

    use iroha_data_model::governance::{
        anonymous_ballot::{
            CreateAnonymousParliamentAttemptV1, ParliamentBallotPurposeV1,
            digests::proposal_digest_v1,
        },
        types::{
            GovernanceAttemptStatusV1, ProposalContentId, ProposalKind, SccpRouteGovernanceProposal,
        },
    };

    use super::*;
    use crate::{
        governance::parliament_anonymous::{
            enactment::{EnactmentV1, enact_v1, record_failure_v1},
            test_driver::certified_attempt_for,
        },
        runtime::taira_keyed_state::fixture_authority,
        smartcontracts::Execute as _,
        state::{CitizenshipRecord, GovernanceProposalStatus},
    };

    fn kind(proposal: &SccpGovernanceProposalV1) -> ProposalKind {
        ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
            proposal: Box::new(proposal.clone()),
        })
    }

    fn gates(stx: &StateTransaction<'_, '_>) -> (bool, bool) {
        (
            super::super::super::parliament_iface::parliament_binding_ballot_available(
                &*stx.world,
                &stx.chain_id,
                stx.network_id,
            ),
            sccp_reconciliation_available(&*stx.world),
        )
    }

    fn bond(stx: &mut StateTransaction<'_, '_>, citizen: &AccountId) {
        let amount = stx.gov.citizenship_bond_amount.clone();
        stx.world.citizens.insert(
            citizen.clone(),
            CitizenshipRecord::new(citizen.clone(), amount, 1),
        );
    }

    /// The certified binding attempt of `proposal` against the State of `stx`, as the
    /// anonymous family records it.
    fn certified(
        stx: &StateTransaction<'_, '_>,
        purpose: ParliamentBallotPurposeV1,
        proposal: &SccpGovernanceProposalV1,
    ) -> (
        iroha_data_model::governance::types::GovernanceAttemptId,
        crate::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1,
    ) {
        let kind = kind(proposal);
        let head = crate::smartcontracts::isi::world::isi::parliament_expected_head_v1(&kind, stx)
            .expect("expected head");
        certified_attempt_for(
            purpose,
            ProposalContentId::derive_v1(&kind),
            proposal_digest_v1(&kind).expect("digest"),
            kind.effect_preimage_hash_v1(),
            head,
        )
    }

    /// An anchor after the certifying closure, at or after the enactment's due time.
    fn due_anchor(
        attempt: &crate::governance::parliament_anonymous::AnonymousParliamentAttemptStateV1,
    ) -> GovernanceAnchorV1 {
        let certificate = attempt.certificate().expect("certificate");
        let closed = certificate.certified_at().expect("certified");
        GovernanceAnchorV1 {
            height: closed.height + 1,
            position: 0,
            timestamp_ms: certificate.enact_at_ms().expect("due"),
        }
    }

    #[test]
    fn the_testnet_authority_opens_both_gates_and_admits_the_recorded_proposal() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        let proposal = proposal(&stx, &register);
        let citizen = authority(21);
        bond(&mut stx, &citizen);
        // Attempt creation freezes the consensus-native NPoS pulse cadence, which Taira has.
        crate::governance::parliament::seed_npos_sortition_cadence_for_tests(&mut stx, 100);

        // The family alone opens reconciliation, never the binding ballot: without the testnet
        // authority the proposal is refused exactly as on mainnet.
        assert_eq!(gates(&stx), (false, true));
        let refused = iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
            proposal: proposal.clone(),
        }
        .execute(&citizen, &mut stx)
        .expect_err("no binding ballot");
        assert!(format!("{refused:?}").contains("ParliamentBallotUnavailable"));

        let authority = fixture_authority::grant(&stx.chain_id, stx.network_id);
        assert_eq!(gates(&stx), (true, true));

        // A binding attempt needs the exact Proposed record of ProposeSccpRouteGovernance.
        let create = CreateAnonymousParliamentAttemptV1 {
            proposal: kind(&proposal),
            attempt_sequence: 0,
        };
        let unrecorded = create
            .clone()
            .execute(&citizen, &mut stx)
            .expect_err("no recorded proposal");
        assert!(format!("{unrecorded:?}").contains("Proposed record"));

        iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
            proposal: proposal.clone(),
        }
        .execute(&citizen, &mut stx)
        .expect("a bonded citizen proposes under the testnet ballot");
        let id = kind(&proposal).fingerprint();
        assert_eq!(
            stx.world
                .governance_proposals
                .get(&id)
                .map(|record| record.status),
            Some(GovernanceProposalStatus::Proposed)
        );
        create
            .clone()
            .execute(&citizen, &mut stx)
            .expect("the binding attempt is admitted");
        let attempt = stx
            .world
            .parliament_anonymous_attempts
            .get(&create.governance_attempt_id())
            .expect("stored attempt");
        assert_eq!(
            *attempt.purpose(),
            ParliamentBallotPurposeV1::TairaTestnet(authority)
        );
        assert_eq!(attempt.attempt().status, GovernanceAttemptStatusV1::Active);
        // The SCCP reads report the anonymous attempt, which the driver and operators follow.
        let latest =
            crate::smartcontracts::isi::sccp::read::native::governance_metadata::latest_attempt(
                &*stx.world,
                create.proposal_content_id(),
            )
            .expect("the latest attempt is reported");
        assert_eq!(latest.id, create.governance_attempt_id());
        assert_eq!(latest.status, GovernanceAttemptStatusV1::Active);
    }

    #[test]
    fn a_binding_attempt_decides_only_sccp_route_governance() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        fixture_authority::grant(&stx.chain_id, stx.network_id);
        let other = ProposalKind::GlobalDataTriggerPermissionGovernance(
            iroha_data_model::governance::types::GlobalDataTriggerPermissionGovernanceProposalV1 {
                authority: authority(22),
                action:
                    iroha_data_model::governance::types::GlobalDataTriggerPermissionGovernanceActionV1::Grant,
            },
        );
        let error = CreateAnonymousParliamentAttemptV1 {
            proposal: other,
            attempt_sequence: 0,
        }
        .execute(&authority(22), &mut stx)
        .expect_err("not an SCCP proposal");
        assert!(format!("{error:?}").contains("SCCP route governance only"));
    }

    #[test]
    fn the_g3_enactment_of_a_testnet_certificate_registers_the_route() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        let register = initialize(&mut stx, chain.instance().0);
        let proposal = proposal(&stx, &register);
        let citizen = authority(21);
        bond(&mut stx, &citizen);
        let authority = fixture_authority::grant(&stx.chain_id, stx.network_id);
        iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
            proposal: proposal.clone(),
        }
        .execute(&citizen, &mut stx)
        .expect("recorded");
        let (id, attempt) = certified(
            &stx,
            ParliamentBallotPurposeV1::TairaTestnet(authority),
            &proposal,
        );
        assert!(
            !attempt.is_terminal(),
            "a binding certificate awaits enactment"
        );
        let at = due_anchor(&attempt);
        assert_eq!(attempt.enactment_due_ms(), Some(at.timestamp_ms));
        // Genesis holds the empty route; the certificate alone registers no revision.
        assert!(
            store::routes::get(&*stx.world, &NETWORK)
                .expect("the empty genesis route")
                .revisions
                .is_empty()
        );

        let EnactmentV1::Applied(enacted) = enact_v1(&mut stx, id, attempt, at).expect("decided")
        else {
            panic!("the certified effect applies");
        };
        assert_eq!(enacted.attempt().status, GovernanceAttemptStatusV1::Enacted);
        assert!(
            store::routes::get(&*stx.world, &NETWORK)
                .expect("the route")
                .revisions
                .contains_key(&register.revision)
        );
        assert_eq!(
            store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
            1
        );
        assert_eq!(
            stx.world
                .governance_proposals
                .get(&kind(&proposal).fingerprint())
                .map(|record| record.status),
            Some(GovernanceProposalStatus::Enacted)
        );
    }

    #[test]
    fn a_testnet_certificate_fails_closed_where_the_testnet_authority_is_absent() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let proposal = {
            let mut stx = block.transaction_for_callback_testing();
            let register = initialize(&mut stx, chain.instance().0);
            let proposal = proposal(&stx, &register);
            let citizen = authority(21);
            bond(&mut stx, &citizen);
            // The proposal is recorded directly: this network never had a binding ballot.
            let record = crate::state::GovernanceProposalRecord {
                proposer: citizen,
                kind: kind(&proposal),
                created_height: 1,
                status: GovernanceProposalStatus::Proposed,
            };
            stx.world
                .put_governance_proposal(kind(&proposal).fingerprint(), record)
                .expect("record");
            stx.apply();
            proposal
        };
        // The effect runs in its own transaction, which a refusal drops.
        let mut stx = block.transaction_for_callback_testing();
        // A certificate that names a testnet authority this chain does not have.
        let claimed =
            iroha_data_model::governance::anonymous_ballot::TairaTestnetBallotAuthorityV1 {
                profile:
                    iroha_data_model::governance::anonymous_ballot::TAIRA_TESTNET_BALLOT_PROFILE_V1,
                activation_plan: [0x51; 32],
                owner_authorization: [0x52; 32],
            };
        let (id, attempt) = certified(
            &stx,
            ParliamentBallotPurposeV1::TairaTestnet(claimed),
            &proposal,
        );
        let at = due_anchor(&attempt);
        assert!(matches!(
            enact_v1(&mut stx, id, attempt.clone(), at).expect("decided"),
            EnactmentV1::EffectFailed
        ));
        drop(stx);
        let mut stx = block.transaction_for_callback_testing();
        let failed = record_failure_v1(&mut stx, id, attempt, at).expect("recorded");
        assert_eq!(
            failed.attempt().status,
            GovernanceAttemptStatusV1::ExecutionFailed
        );
        assert!(
            store::routes::get(&*stx.world, &NETWORK)
                .expect("the empty genesis route")
                .revisions
                .is_empty()
        );
        assert_eq!(
            store::governance_revision(&*stx.world, &SccpGovernanceSubjectV1::Route(NETWORK)),
            0
        );
        assert_eq!(
            stx.world
                .governance_proposals
                .get(&kind(&proposal).fingerprint())
                .map(|record| record.status),
            Some(GovernanceProposalStatus::ExecutionFailed)
        );
    }

    const TESTNET: SccpNetworkV1 = SccpNetworkV1::TonTestnet;

    /// `profile-actions-v1v2.json` of Taira's TON-testnet profile proposal, verbatim: version 1
    /// (the first TON-testnet activation must select it) and version 2 (its freshness extension).
    const LIVE_PROFILE_ACTIONS: &str = r#"[{"action": "activate_light_client_profile", "payload": {"network": {"network": "ton_testnet", "profile": null}, "profile_hash": "24B3C78FCDF409C2870E4E32AA8400472BA2196075437390E29F33ACCEC16D18", "version": 1}}, {"action": "activate_light_client_profile", "payload": {"network": {"network": "ton_testnet", "profile": null}, "profile_hash": "D21C1806C417EDCAAADA6BC7F583AF2853EA2DDF3BB8531C7C42F52932CA5795", "version": 2}}]"#;

    /// The retained committee of `initialize` on a world with no TON-testnet profile and no
    /// TON-testnet route, and the first TON-testnet actions: the live activations of profile
    /// versions 1 and 2 and a `RegisterRoute` of revision 1 with a 1000 XOR cap pinned to the
    /// current generation, decoded from the JSON shape the operator's derivation writes.
    fn ton_testnet_pair(
        stx: &mut StateTransaction<'_, '_>,
        instance: [u8; 32],
    ) -> (Vec<SccpGovernanceActionV1>, SccpRegisterRouteActionV1) {
        use iroha_data_model::sccp::deployment::{SccpTonCodeRefV1, SccpTonDeploymentV1};
        use iroha_sccp::v1::ton_cell::{TonMinterInitV1, locked_code_refs, minter_account_id};

        store::parameters::set(stx, Some(SccpParametersV1::taira_default()));
        escrow::create_route_escrows(stx).expect("genesis route escrows");
        assert!(!store::routes::contains(&*stx.world, &TESTNET));
        assert!(store::light_client_profiles::get(&*stx.world, &(TESTNET, 1)).is_none());
        let mut generation = sample_generation_at(1, 1);
        generation.members = (1..=4)
            .map(|seed| {
                Some(SccpGenerationMemberV1 {
                    lane_id: LaneId::new(0),
                    validator: authority(seed),
                    activation_height: 1,
                })
            })
            .collect();
        install_generation(stx, 1, &generation).expect("retained resolved committee fixture");
        store::committee_current::set(stx, 1);

        let profiles: Vec<SccpGovernanceActionV1> =
            norito::json::from_str(LIVE_PROFILE_ACTIONS).expect("the live profile actions decode");
        let compiled = [
            iroha_sccp::light_client::profile::TON_TESTNET,
            iroha_sccp::light_client::profile::TON_TESTNET_V2,
        ];
        assert_eq!(
            profiles,
            compiled
                .iter()
                .zip(1..)
                .map(|(profile, version)| {
                    SccpGovernanceActionV1::ActivateLightClientProfile(
                        iroha_data_model::sccp::governance::SccpActivateLightClientProfileActionV1 {
                            network: TESTNET,
                            version,
                            profile_hash: profile.profile_hash(),
                        },
                    )
                })
                .collect::<Vec<_>>()
        );
        assert_eq!(
            iroha_sccp::light_client::profile::LATEST_PROFILES.ton_for(TESTNET),
            Some(&compiled[1])
        );

        let [minter_code, wallet_code, bucket_code] = locked_code_refs();
        let pin = sample_pin(&generation);
        let max_supply = 1_000_000_000_000;
        let master_account = minter_account_id(
            &TonMinterInitV1 {
                network: TESTNET,
                taira_network_id: *stx.network_id().as_bytes(),
                consensus_instance: instance,
                route_revision: 1,
                max_supply,
                pin,
                keys: generation.keys.clone(),
                wallet_code,
                bucket_code,
            },
            minter_code,
        )
        .expect("the native StateInit");
        let register = SccpRegisterRouteActionV1 {
            network: TESTNET,
            revision: 1,
            deployment: SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
                master_account,
                minter_code,
                wallet_code,
                bucket_code,
            }),
            max_wrapped_supply: max_supply,
            initial_committee: pin,
        };
        let code = |code: SccpTonCodeRefV1| {
            format!(
                r#"{{"depth": {}, "hash": "{}"}}"#,
                code.depth,
                hex::encode_upper(code.hash)
            )
        };
        let json = format!(
            r#"[{{"action": "register_route", "payload": {{"deployment": {{"deployment": {{"bucket_code": {}, "master_account": "{}", "minter_code": {}, "wallet_code": {}}}, "family": "ton"}}, "initial_committee": {{"committee_root": "{}", "generation": {}, "start_height": {}, "until_ms": {}}}, "max_wrapped_supply": "{}", "network": {{"network": "ton_testnet", "profile": null}}, "revision": 1}}}}]"#,
            code(bucket_code),
            hex::encode_upper(master_account),
            code(minter_code),
            code(wallet_code),
            hex::encode_upper(pin.committee_root),
            pin.generation,
            pin.start_height,
            pin.until_ms,
            max_supply,
        );
        let decoded: Vec<SccpGovernanceActionV1> =
            norito::json::from_str(&json).expect("the derived RegisterRoute decodes");
        assert_eq!(decoded, vec![SccpGovernanceActionV1::RegisterRoute(register)]);
        (profiles, register)
    }

    /// `actions` with `base_revisions` = `S(P)` at revision 0, as the proposal builder writes.
    fn pair_proposal(
        stx: &StateTransaction<'_, '_>,
        actions: Vec<SccpGovernanceActionV1>,
    ) -> SccpGovernanceProposalV1 {
        let mut proposal = SccpGovernanceProposalV1 {
            network_id: *stx.network_id(),
            base_revisions: Vec::new(),
            actions,
        };
        proposal.base_revisions = proposal
            .subjects()
            .into_iter()
            .map(|subject| (subject, 0).into())
            .collect();
        assert_eq!(
            proposal.subjects(),
            vec![
                SccpGovernanceSubjectV1::Route(TESTNET),
                SccpGovernanceSubjectV1::LightClient(TESTNET),
            ]
        );
        proposal
            .validate_static(stx.network_id())
            .expect("static Propose checks");
        proposal
    }

    #[test]
    fn one_testnet_certificate_activates_the_ton_testnet_profiles_then_registers_its_route() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let mut stx = block.transaction_for_callback_testing();
        let (profiles, register) = ton_testnet_pair(&mut stx, chain.instance().0);
        let mut actions = profiles;
        actions.push(SccpGovernanceActionV1::RegisterRoute(register));
        let proposal = pair_proposal(&stx, actions);
        let citizen = authority(21);
        bond(&mut stx, &citizen);
        let authority = fixture_authority::grant(&stx.chain_id, stx.network_id);
        assert_eq!(gates(&stx), (true, true));
        iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
            proposal: proposal.clone(),
        }
        .execute(&citizen, &mut stx)
        .expect("recorded");
        let (id, attempt) = certified(
            &stx,
            ParliamentBallotPurposeV1::TairaTestnet(authority),
            &proposal,
        );
        let at = due_anchor(&attempt);

        let EnactmentV1::Applied(enacted) = enact_v1(&mut stx, id, attempt, at).expect("decided")
        else {
            panic!("the certified pair applies");
        };
        assert_eq!(enacted.attempt().status, GovernanceAttemptStatusV1::Enacted);
        assert_eq!(
            stx.world
                .governance_proposals
                .get(&kind(&proposal).fingerprint())
                .map(|record| record.status),
            Some(GovernanceProposalStatus::Enacted)
        );
        // Both versions are recorded from the next height, where version 2 is the active one.
        let next = header.height().get() + 1;
        for (version, profile) in [
            (1, iroha_sccp::light_client::profile::TON_TESTNET),
            (2, iroha_sccp::light_client::profile::TON_TESTNET_V2),
        ] {
            let activation = store::light_client_profiles::get(&*stx.world, &(TESTNET, version))
                .expect("profile");
            assert_eq!(activation.activation_height, next);
            assert_eq!(activation.profile_hash, profile.profile_hash());
        }
        let catalog = iroha_sccp::light_client::profile::SccpLcProfileCatalogV1::compiled();
        let active = light_clients::active_profiles_at(&*stx.world, next, &catalog);
        assert_eq!(
            catalog
                .resolve(&active)
                .expect("compiled")
                .ton_for(TESTNET),
            Some(&iroha_sccp::light_client::profile::TON_TESTNET_V2)
        );
        // The first activation installed the route with its escrow account.
        let escrow = escrow::escrow_account(stx.network_id(), TESTNET).expect("escrow id");
        assert!(stx.world.account(&escrow).is_ok(), "escrow registered");
        let route = store::routes::get(&*stx.world, &TESTNET).expect("the installed route");
        assert_eq!(route.escrow, escrow);
        // The registration in the same effect staged revision 1 with the derived deployment.
        let revision = route.revisions.get(&1).expect("revision 1");
        assert_eq!(
            revision,
            &SccpRouteRevisionV1::staged(
                register.revision,
                register.deployment,
                register.initial_committee,
                register.max_wrapped_supply,
                header.height().get(),
            )
        );
        assert_eq!(revision.activation, SccpRouteActivationV1::Staged);
        assert_eq!(
            store::destination_words::get(&*stx.world, &register.deployment.destination_word()),
            Some(&(TESTNET, register.revision))
        );
        for subject in [
            SccpGovernanceSubjectV1::Route(TESTNET),
            SccpGovernanceSubjectV1::LightClient(TESTNET),
        ] {
            assert_eq!(store::governance_revision(&*stx.world, &subject), 1);
        }
    }

    #[test]
    fn a_route_before_its_profile_refuses_and_rolls_back_both() {
        let (chain, header) = parliament_chain_and_header();
        let mut block = chain.state().block(header);
        let (proposal, authority, register) = {
            let mut stx = block.transaction_for_callback_testing();
            let (profiles, register) = ton_testnet_pair(&mut stx, chain.instance().0);
            let mut actions = vec![SccpGovernanceActionV1::RegisterRoute(register)];
            actions.extend(profiles);
            let proposal = pair_proposal(&stx, actions);
            let citizen = authority(21);
            bond(&mut stx, &citizen);
            let authority = fixture_authority::grant(&stx.chain_id, stx.network_id);
            iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
                proposal: proposal.clone(),
            }
            .execute(&citizen, &mut stx)
            .expect("recorded");
            stx.apply();
            (proposal, authority, register)
        };
        // The reducer names the refusal of the first action.
        {
            let mut stx = block.transaction_for_callback_testing();
            let error = enact(
                &mut stx,
                CERTIFICATE_ID,
                EFFECT_HASH,
                casting_open(),
                &proposal,
            )
            .expect_err("no TON-testnet route before its profile");
            let text = error.to_string();
            assert!(
                text.contains("action 0") && text.contains("no route to ton-testnet"),
                "{text}"
            );
        }
        // Through the Parliament path the effect fails and its transaction is dropped.
        let mut stx = block.transaction_for_callback_testing();
        let (id, attempt) = certified(
            &stx,
            ParliamentBallotPurposeV1::TairaTestnet(authority),
            &proposal,
        );
        let at = due_anchor(&attempt);
        assert!(matches!(
            enact_v1(&mut stx, id, attempt.clone(), at).expect("decided"),
            EnactmentV1::EffectFailed
        ));
        drop(stx);
        let mut stx = block.transaction_for_callback_testing();
        let failed = record_failure_v1(&mut stx, id, attempt, at).expect("recorded");
        assert_eq!(
            failed.attempt().status,
            GovernanceAttemptStatusV1::ExecutionFailed
        );
        assert_eq!(
            stx.world
                .governance_proposals
                .get(&kind(&proposal).fingerprint())
                .map(|record| record.status),
            Some(GovernanceProposalStatus::ExecutionFailed)
        );
        assert!(!store::routes::contains(&*stx.world, &TESTNET));
        for version in [1, 2] {
            assert!(store::light_client_profiles::get(&*stx.world, &(TESTNET, version)).is_none());
        }
        let escrow = escrow::escrow_account(stx.network_id(), TESTNET).expect("escrow id");
        assert!(stx.world.account(&escrow).is_err(), "no escrow");
        assert!(!store::destination_words::contains(
            &*stx.world,
            &register.deployment.destination_word()
        ));
        for subject in [
            SccpGovernanceSubjectV1::Route(TESTNET),
            SccpGovernanceSubjectV1::LightClient(TESTNET),
        ] {
            assert_eq!(store::governance_revision(&*stx.world, &subject), 0);
        }
    }
}
