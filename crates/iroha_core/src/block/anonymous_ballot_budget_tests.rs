// The per-block anonymous-ballot budget of block validation
// (`specs/parliament_private_ballot_design.md` §3.6, §3.10, §12.3 slice 4): every ballot input
// is charged against the `gov.parliament_ballot` value and the boards the block's parent
// commits, before any input executes.

#[test]
fn anonymous_ballot_budget_is_judged_against_the_committed_parent_world() {
    use crate::governance::parliament_anonymous::ballot_input::tests::{
        AYE_0, AYE_1, AYE_2, CastingFixtureV1, authorization, envelope, pinned_offset, stamped,
    };
    use iroha_data_model::{
        governance::anonymous_ballot::{BallotScopeV1, CanonicalAnonymousBallotEnvelopeV1},
        parameter::{Parameter, ParliamentBallotParametersV1},
    };

    let fixture = CastingFixtureV1::open();
    let state = fixture.state();
    let key_pair = KeyPair::try_from_seed(vec![0x57; 32], Algorithm::Ed25519)
        .expect("deterministic leader key");
    let carrier = |ballots: Vec<CanonicalAnonymousBallotEnvelopeV1>| {
        let mut builder = iroha_data_model::block::builder::BlockBuilder::new(
            fixture.next_header(fixture.closing_ms() - 5),
        );
        for ballot in ballots {
            builder.push_anonymous_ballot(ballot);
        }
        builder.build_with_signature(0, key_pair.private_key())
    };
    let refusal = |block: &SignedBlock| {
        let state_block = state.block(block.header());
        match ValidBlock::validate_anonymous_ballot_budget(block, &state_block) {
            Ok(()) => None,
            Err(BlockValidationError::ExecutionContextInvalid(message)) => Some(message),
            Err(other) => panic!("a verdict on the block, never a local refusal: {other:?}"),
        }
    };

    // A block without ballots reads nothing, and the default budget carries two ballots.
    assert_eq!(refusal(&carrier(Vec::new())), None);
    let full = carrier(vec![envelope(AYE_0), envelope(AYE_1)]);
    assert_eq!(refusal(&full), None);

    // One ballot more than `B_work`, one carrier twice and a scope without a sealed board
    // each invalidate the block; nothing is executed to find out.
    let default = ParliamentBallotParametersV1::default();
    assert_eq!(
        refusal(&carrier(vec![
            envelope(AYE_0),
            envelope(AYE_1),
            envelope(AYE_2)
        ])),
        Some(format!(
            "the block carries more than {} anonymous ballots",
            default.max_verification_reservations_per_block
        ))
    );
    assert_eq!(
        refusal(&carrier(vec![envelope(AYE_0), envelope(AYE_0)])),
        Some("the block carries one anonymous-ballot carrier twice".to_owned())
    );
    let mut foreign = authorization(AYE_1);
    foreign.scope = BallotScopeV1::new([0xee; 64]);
    assert_eq!(
        refusal(&carrier(vec![stamped(&foreign, pinned_offset(AYE_1))])),
        Some("an anonymous-ballot input names a scope without a sealed board".to_owned())
    );

    // A smaller budget written by the block itself is invisible: the parent's value judges.
    let mut state_block = state.block(full.header());
    state_block
        .world
        .set_parameter_for_testing(Parameter::Custom(
            ParliamentBallotParametersV1 {
                max_verification_reservations_per_block: 1,
                ..default
            }
            .to_custom_parameter()
            .expect("ballot parameters"),
        ))
        .expect("the block overlay takes the value");
    ValidBlock::validate_anonymous_ballot_budget(&full, &state_block)
        .expect("the budget of the committed parent");
}

#[test]
fn ballot_budget_defers_a_local_parent_policy_refusal_and_retries_the_same_block() {
    use crate::governance::parliament_anonymous::ballot_input::{
        BallotBlockBudgetV1,
        tests::{AYE_0, CastingFixtureV1, envelope},
    };
    use iroha_data_model::parameter::{Parameter, ParliamentBallotParametersV1};

    let fixture = CastingFixtureV1::open();
    let state = fixture.state();
    {
        let mut parent = state.world.block();
        parent
            .set_parameter_for_testing(Parameter::Custom(
                ParliamentBallotParametersV1::default()
                    .to_custom_parameter()
                    .unwrap(),
            ))
            .unwrap();
        parent.commit();
    }
    let leader = KeyPair::try_from_seed(vec![0x58; 32], Algorithm::Ed25519).unwrap();
    let mut builder = iroha_data_model::block::builder::BlockBuilder::new(
        fixture.next_header(fixture.closing_ms() - 5),
    );
    builder.push_anonymous_ballot(envelope(AYE_0));
    let block = builder.build_with_signature(0, leader.private_key());
    let state_block = state.block(block.header());
    let parameters = state_block.world.parameters.get_before_block();
    let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    norito::with_decode_limits_scope(limits, || {
        assert!(BallotBlockBudgetV1::of(parameters).unwrap_err().is_local());
        let refusal = ValidBlock::validate_anonymous_ballot_budget(&block, &state_block)
            .expect_err("the parent policy read is unfinished");
        let BlockValidationError::ExecutionDeferred(original) = refusal else {
            panic!("a local decoder refusal must never invalidate this block");
        };
        assert!(original.decode_refusal().is_some());
    });
    ValidBlock::validate_anonymous_ballot_budget(&block, &state_block)
        .expect("the same block fits the same committed policy");
}

#[test]
fn application_ballot_budget_follows_parent_closing_time_and_committed_nullifier() {
    use crate::{
        governance::{
            application_poll::{scope_key, test_ballot},
            parliament_anonymous::ballot_input::{
                BallotInputOutcomeV1 as Outcome, execute_ballot_input,
            },
        },
        queue::Queue,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_data_model::{
        block::{BlockHeader, consensus::SumeragiRootScope},
        governance::anonymous_ballot::AnonymousBallotRejectionV1 as Reject,
        parameter::CustomParameter,
    };
    use iroha_primitives::{json::Json, time::TimeSource};
    use std::{borrow::Cow, num::NonZeroUsize, sync::Arc, time::Duration};

    let (seats, frame) = test_ballot();
    let decoded = frame.envelope().unwrap();
    let scope = &decoded.ballot.scope;
    let nf = *decoded.ballot.nullifier.as_bytes();
    let roster: Vec<_> = seats
        .into_iter()
        .enumerate()
        .map(|(index, seat)| ([(index + 1) as u8; 32], seat, 1_u64))
        .collect();
    let record = |voted: bool| {
        let entries = if voted {
            vec![(nf, 1_u8, [7_u8; 32], 1_u64, 0_u32)]
        } else {
            vec![]
        };
        norito::encode_canonical(&(
            (1_700_000_u64, 1_900_000_u64, 22_u8),
            roster.clone(),
            entries,
            [0_u8, u8::from(voted), 0],
        ))
        .unwrap()
    };
    let leader = KeyPair::try_from_seed(vec![0x5a; 32], Algorithm::Ed25519).unwrap();
    for parent_ms in [1_699_999_u64, 1_899_999, 1_900_000] {
        let mut config = TestChainConfig::new(World::new(), 1_000);
        let marker =
            crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
                .unwrap();
        config.genesis_parameters.push(Parameter::Custom(marker));
        config
            .genesis_parameters
            .push(Parameter::Custom(CustomParameter::new(
                "application_poll_stamp_v1".parse().unwrap(),
                Json::new(22_u8),
            )));
        // Bootstrap transactions advance the signed genesis timestamp.
        // Use a real post-genesis block to set the exact parent time.
        let mut chain = CertifiedTestChain::start(config).unwrap();
        chain.commit_at(parent_ms, vec![]);
        let state = chain.state();
        let mut builder = iroha_data_model::block::builder::BlockBuilder::new(BlockHeader::new(
            (chain.height() + 1).try_into().unwrap(),
            None,
            None,
            parent_ms + 2,
            0,
        ));
        builder.push_anonymous_ballot(frame.clone());
        let proposal = builder.build_with_signature(0, leader.private_key());
        let check = |bytes| {
            // Install only the parent row. This test exercises block budget
            // validation, independently of proof execution and admission.
            let mut parent = state.world.block();
            parent.smart_contract_state.insert(scope_key(scope), bytes);
            parent.commit();
            let mut overlay = state.block(proposal.header());
            assert_eq!(
                overlay.native_execution_tip().unwrap().creation_time_ms(),
                parent_ms
            );
            // An overlay write must not affect what the proposer was allowed
            // to select, including a vote arriving exactly at the deadline.
            overlay
                .world
                .smart_contract_state
                .insert(scope_key(scope), record(true));
            ValidBlock::validate_anonymous_ballot_budget(&proposal, &overlay)
        };
        let decided = |result: Result<(), BlockValidationError>| {
            assert!(
                matches!(result, Err(BlockValidationError::ExecutionContextInvalid(message))
                if message == "the parent already decided this application ballot")
            );
        };
        decided(check(record(true)));
        if parent_ms == 1_900_000 {
            decided(check(record(false)));
            continue;
        }
        check(vec![0xff]).expect("execution owns a local failure to read the record");
        check(record(false)).expect("a proposal may cross either deadline");

        // The published ballot fixture has a fixed NetworkId. Execute the very
        // same proposal against its proof-bound component State, using the same
        // committed row as above. A component has no native time anchor.
        let mut world = World::new();
        let marker =
            crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
                .unwrap();
        let foundation = crate::runtime::release_catalog()
            .unwrap()
            .global_foundation(marker.id())
            .unwrap();
        crate::runtime::ironwood::install_selection_for_test(
            &mut world,
            &foundation.selection,
            foundation.definitions.clone(),
        );
        let mut parent = world.block();
        parent
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                SumeragiRootScope::Global,
            ))
            .unwrap();
        parent
            .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                "application_poll_stamp_v1".parse().unwrap(),
                Json::new(22_u8),
            )))
            .unwrap();
        parent
            .smart_contract_state
            .insert(scope_key(scope), record(false));
        parent.commit();
        let component = State::new_with_chain_and_network_id_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("application-budget"),
            decoded.network_id,
        );
        let (_clock, time) = TimeSource::new_mock(Duration::from_millis(parent_ms.max(1_700_000)));
        let queue = Arc::new(Queue::test(Default::default(), &time));
        queue
            .push(
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
                    TransactionEntrypoint::AnonymousBallot(frame.clone()),
                )),
                component.view(),
            )
            .unwrap();
        let offered = || {
            queue
                .bounded_pending_inputs(&component.view(), NonZeroUsize::new(8).unwrap())
                .unwrap()
                .len()
        };
        assert_eq!(offered(), 1);

        let mut overlay = component.block(proposal.header());
        assert!(overlay.native_execution_tip().is_none());
        ValidBlock::validate_anonymous_ballot_budget(&proposal, &overlay).unwrap();
        let mut tx = overlay.try_transaction().unwrap();
        let outcome = execute_ballot_input(&mut tx, &frame, 0, false).unwrap();
        if parent_ms < 1_700_000 {
            assert_eq!(outcome, Outcome::Accepted);
            tx.apply();
            overlay.commit_world_overlay_for_testing().unwrap();
            assert_eq!(
                offered(),
                0,
                "the committed nullifier suppresses a stale queue entry"
            );
            let next = component.block(BlockHeader::new(
                (chain.height() + 2).try_into().unwrap(),
                None,
                None,
                1_700_003,
                0,
            ));
            decided(ValidBlock::validate_anonymous_ballot_budget(
                &proposal, &next,
            ));
        } else {
            assert_eq!(outcome, Outcome::Rejected(Reject::OutsideCastingWindow));
        }
    }
}
