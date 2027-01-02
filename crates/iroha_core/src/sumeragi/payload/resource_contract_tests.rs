//! Follower stage of the resource contract (`specs/zk_resource_contract.json`): the block the
//! proposer assembles around the largest includable transaction fits the committed payload
//! limit and executes through the production payload decoder and executor. A transaction
//! routed to a native lane is admitted under the coherent transaction cap and selected
//! within the lane's separate committed budget.
use super::*;
use crate::{
    state::World,
    sumeragi::{
        lanes::{executor::LaneTransactions, global::QueueLaneTransactions},
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    isi::{InstructionBox, Log, Register, privacy::SchedulePrivacyConsensusPolicyUpdateV1},
    level::Level,
    parameter::{
        Parameter,
        system::{
            BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES, LANE_BATCH_FRAMING_RESERVE_BYTES,
            SumeragiParameter, SumeragiParameters, TransactionParameter,
            resource_coherence::maximal_action_transaction_bytes,
        },
    },
    privacy::PrivacyConsensusLimitsV1,
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRoute,
    },
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_model_base::{peer::PeerId, topology::DataSpaceId};
use std::sync::Arc;

#[test]
fn only_packed_ballots_get_the_reserved_prefix_beyond_the_advisory_hint() {
    use crate::governance::parliament_anonymous::ballot_input::tests::{
        AYE_0, AYE_1, AYE_2, CastingFixtureV1, envelope,
    };
    use iroha_data_model::{
        governance::anonymous_ballot::ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1 as WIRE,
        transaction::TransactionEntrypoint,
    };
    use std::{borrow::Cow, sync::Arc};
    let fixture = CastingFixtureV1::open();
    let state = fixture.state();
    let now = Duration::from_millis(fixture.closing_ms() - 5_000);
    let (_guard, clock) = TimeSource::new_mock(now);
    let queue = Arc::new(Queue::test(Default::default(), &clock));
    let choose = |bytes| {
        select_with_input_limit(
            &state.view(),
            &queue,
            bytes,
            1,
            &MergeProposal::default(),
            now,
        )
        .expect("global selection")
    };
    assert_eq!(choose(usize::MAX).slots, 1);
    for index in [AYE_0, AYE_1, AYE_2] {
        let tx = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
            TransactionEntrypoint::AnonymousBallot(envelope(index)),
        ));
        queue.push(tx, state.view()).expect("verified carrier");
    }
    for count in 0..=2 {
        let selected = choose(count * WIRE);
        assert_eq!(selected.transactions.len(), count);
        assert_eq!(selected.slots, 1 + count, "only one optional input");
    }
    let generous = choose(3 * WIRE);
    assert_eq!(
        generous.transactions.len(),
        2,
        "parent work budget still binds"
    );
    assert_eq!(generous.slots, 3);
    let full = select_with_input_limit(
        &state.view(),
        &queue,
        usize::MAX,
        0,
        &MergeProposal::default(),
        now,
    )
    .unwrap();
    assert_eq!((full.slots, full.inspected, full.candidates), (0, 0, 0));
    assert!(full.transactions.is_empty());
    assert_eq!(queue.active_len(), 3);
}

/// Transaction bytes the fixture chain's global proposer can select: the smallest
/// committed transaction cap (`MAX_TX_BYTES_FLOOR_V1`).
const INCLUDABLE: u32 = 1024 * 1024;
/// The committed payload limit of the fixture chain.
const MAX_BLOCK_BYTES: u32 = BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES + INCLUDABLE;

/// Small limits installed by the original signed genesis, including an actual governed
/// privacy tightening at height two. No decoded World policy bypasses final coherence.
/// One maximal privacy action with its required context (one signer) fits the cap; the
/// transaction and block privacy budgets keep the cap itself.
fn bounded_config(cap: u32) -> TestChainConfig {
    let signatures = std::num::NonZeroU64::MIN;
    let context = maximal_action_transaction_bytes(0, signatures).unwrap();
    let action = u32::try_from(u64::from(cap) - context).unwrap();
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_parameters.extend([
        Parameter::Transaction(TransactionParameter::MaxTxBytes(
            std::num::NonZeroU64::new(u64::from(cap)).unwrap(),
        )),
        Parameter::Transaction(TransactionParameter::MaxSignatures(signatures)),
        Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
            std::num::NonZeroU32::new(BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES + cap).unwrap(),
        )),
    ]);
    config.genesis_instructions.push(
        SchedulePrivacyConsensusPolicyUpdateV1::new(
            2,
            PrivacyConsensusLimitsV1 {
                max_proof_bytes_per_action: action,
                max_action_bytes: action,
                max_privacy_bytes_per_transaction: cap,
                max_privacy_bytes_per_block: cap,
                max_statement_and_encrypted_output_bytes_per_transaction: action.min(
                    iroha_data_model::privacy::TAIRA_PRIVACY_MAX_STATEMENT_AND_ENCRYPTED_OUTPUT_BYTES_PER_TRANSACTION_V1,
                ),
                ..PrivacyConsensusLimitsV1::taira_default()
            },
        )
        .into(),
    );
    config
}

fn chain() -> (CertifiedTestChain, KeyPair) {
    assert_eq!(
        u64::from(INCLUDABLE),
        iroha_data_model::parameter::system::MAX_TX_BYTES_FLOOR_V1
    );
    let prepared = CertifiedTestChain::prepare(bounded_config(INCLUDABLE)).unwrap();
    let clock = prepared.clock.clone();
    (CertifiedTestChain::from_prepared(prepared).unwrap(), clock)
}

/// Canonical framed bytes, measured independently of admission so refused inputs can be sized.
fn framed_len(transaction: &SignedTransaction) -> usize {
    norito::to_bytes(transaction)
        .expect("canonical signed frame")
        .len()
}

/// Both real envelope admission and the follower reject the same over-cap bytes/reason.
fn assert_cap_rejected(chain: &CertifiedTestChain, transaction: &SignedTransaction, cap: u32) {
    let (_, time) = TimeSource::new_mock(transaction.creation_time() + Duration::from_millis(1));
    let view = chain.state().view();
    let limits = view.world().parameters().transaction();
    let crypto = iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
        iroha_crypto::Algorithm::Ed25519,
        iroha_crypto::Algorithm::Secp256k1,
    ])
    .expect("explicit payload fixture policy");
    let admission = AcceptedTransaction::accept_with_time_source(
        transaction.clone(),
        &chain.network_id(),
        Duration::from_secs(1),
        limits,
        &crypto,
        &time,
    );
    let follower = AcceptedTransaction::validate_with_now(
        transaction,
        &chain.network_id(),
        Duration::from_secs(1),
        limits,
        &crypto,
        transaction.creation_time(),
    );
    let reason = format!(
        "Transaction size {} bytes exceeds limit {cap} bytes",
        framed_len(transaction)
    );
    let Err(crate::tx::AcceptTransactionFail::TransactionLimit(admission)) = admission else {
        panic!("admission must reject the exact transaction cap violation");
    };
    let Err(crate::tx::AcceptTransactionFail::TransactionLimit(follower)) = follower else {
        panic!("follower must reject the exact transaction cap violation");
    };
    assert_eq!(admission.reason, reason);
    assert_eq!(follower.reason, reason);
}

/// A `Log` transaction of the clock account whose framed length is exactly `target`.
fn sized(
    chain: &CertifiedTestChain,
    clock: &KeyPair,
    target: u32,
    created_ms: u64,
) -> SignedTransaction {
    let sign = |message_len: usize| {
        chain.sign(
            clock,
            [InstructionBox::from(Log::new(
                Level::DEBUG,
                "x".repeat(message_len),
            ))],
            created_ms,
        )
    };
    let target = usize::try_from(target).unwrap();
    let slack = 1_024;
    let probe = framed_len(&sign(target - slack));
    let transaction = sign(target - slack + (target - probe));
    assert_eq!(framed_len(&transaction), target);
    transaction
}

/// A carrier sized independently of the inner signed admission limit.
fn sized_lane_carrier(
    chain: &CertifiedTestChain,
    clock: &KeyPair,
    target: u32,
    created_ms: u64,
) -> SignedTransaction {
    let probe = sized(chain, clock, target, created_ms);
    let carrier_len = norito::encode_canonical(&TransactionEntrypoint::External(probe.clone()))
        .unwrap()
        .len();
    let overhead = carrier_len.checked_sub(framed_len(&probe)).unwrap();
    let signed_target = target
        .checked_sub(u32::try_from(overhead).unwrap())
        .unwrap();
    let transaction = sized(chain, clock, signed_target, created_ms);
    assert_eq!(
        norito::encode_canonical(&TransactionEntrypoint::External(transaction.clone()))
            .unwrap()
            .len(),
        usize::try_from(target).unwrap()
    );
    transaction
}

/// The proposer's assembled maximum is a valid block for the follower, and the reserve is
/// packing policy: two cap-valid transactions whose aggregate exceeds the selection budget
/// can still fit the actual block payload and execute. An individual over-cap transaction
/// is rejected by both admission and the follower under the coherent committed policy.
#[test]
fn follower_accepts_the_assembled_maximum_and_the_reserve_is_packing_policy() {
    let (mut chain, clock) = chain();
    let parameters = chain.state().view().world().parameters().clone();
    assert_eq!(parameters.sumeragi().max_block_bytes.get(), MAX_BLOCK_BYTES);
    assert_eq!(
        parameters.max_includable_transaction_bytes(TransactionInclusionRoute::Global),
        u64::from(INCLUDABLE)
    );
    let limit = usize::try_from(MAX_BLOCK_BYTES).unwrap();
    let admission = |chain: &CertifiedTestChain, transaction: &SignedTransaction| {
        let view = chain.state().view();
        let (_, time) =
            TimeSource::new_mock(transaction.creation_time() + Duration::from_millis(1));
        let accepted = AcceptedTransaction::accept_with_time_source(
            transaction.clone(),
            &chain.network_id(),
            Duration::from_secs(1),
            view.world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
            &time,
        )
        .expect("within the transaction cap");
        check_includable_transaction(
            view.world(),
            &view.nexus().dataspace_catalog,
            0,
            chain.height() + 1,
            &accepted,
        )
    };

    // Height 2: the largest includable transaction.
    let largest = sized(&chain, &clock, INCLUDABLE, 1_500);
    assert_eq!(
        (admission(&chain, &largest)).expect("completed fixture operation"),
        ()
    );
    let wire = chain
        .proposal(None, vec![largest.clone()])
        .resultless_proposal_wire_len()
        .unwrap();
    // The block wire adds its header fields, the version byte and the Norito header to the
    // transaction; the proposer's reserve covers that framing.
    let framing = wire - usize::try_from(INCLUDABLE).unwrap();
    assert!(wire <= limit, "the assembled maximum fits: {wire}");
    assert!(
        framing > 1 + norito::core::Header::SIZE
            && framing <= BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES as usize,
        "block framing of one transaction: {framing} bytes"
    );
    assert_eq!(chain.commit(vec![largest]), vec![true]);
    assert_eq!(chain.height(), 2);

    // An individual cap+1 transaction is invalid at both real entrypoints. Canonical byte
    // measurement grants no proposal authority; the actual proposal helper also rejects it.
    let one_over = sized(&chain, &clock, INCLUDABLE + 1, 2_500);
    assert_cap_rejected(&chain, &one_over, INCLUDABLE);

    // Height 3: two individually cap-valid inputs exceed the proposer's total selection
    // budget by one byte. Selection skips one, but an actually fitting block is still valid.
    let window = vec![
        sized(&chain, &clock, INCLUDABLE / 2, 2_500),
        sized(&chain, &clock, INCLUDABLE / 2 + 1, 2_501),
    ];
    assert_eq!(
        window.iter().map(framed_len).sum::<usize>(),
        INCLUDABLE as usize + 1
    );
    let (_, time) = TimeSource::new_mock(Duration::from_millis(2_502));
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    for transaction in &window {
        assert_eq!(admission(&chain, transaction).unwrap(), ());
        let accepted = AcceptedTransaction::accept_with_time_source(
            transaction.clone(),
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &time,
        )
        .expect("each input is below the committed cap");
        assert_eq!(accepted.encoded_len(), framed_len(transaction));
        queue
            .push(accepted, chain.state().view())
            .expect("cap-valid queue admission");
    }
    assert_eq!(
        select(
            &chain.state().view(),
            &queue,
            INCLUDABLE as usize,
            &MergeProposal::default(),
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .len(),
        1
    );
    let wire = chain
        .proposal(None, window.clone())
        .resultless_proposal_wire_len()
        .unwrap();
    assert!(wire > INCLUDABLE as usize + 1 && wire <= limit);
    assert_eq!(chain.commit(window), vec![true, true]);
    assert_eq!(chain.height(), 3);

    // Six distinct, individually valid cap-sized inputs exceed the actual payload limit.
    // This isolates the signed header size rule from the independent transaction cap.
    let oversized = (0..6)
        .map(|index| sized(&chain, &clock, INCLUDABLE, 3_500 + index))
        .collect::<Vec<_>>();
    for transaction in &oversized {
        assert_eq!(admission(&chain, transaction).unwrap(), ());
    }
    let wire = chain
        .proposal(None, oversized)
        .resultless_proposal_wire_len()
        .unwrap();
    assert!(
        wire > limit,
        "valid inputs cannot be assembled beyond the payload cap: {wire}"
    );
}

/// Transaction bytes the lane fixture chain's global proposer can select: the smallest
/// committed transaction cap.
const LANE_FIXTURE_GLOBAL: u32 = 1024 * 1024;
/// Remaining global selection bytes after other proposal contents have reserved space.
const RESIDUAL_GLOBAL_BUDGET: u32 = 8 * 1024;
/// Transaction bytes the fixture lane's proposer can select: below the committed global cap.
const LANE_FIXTURE_LANE: u32 = 24 * 1024;
/// The fixture's native lane.
const LANE_FIXTURE_ID: LaneId = LaneId::new(2);

/// A certified chain whose signed genesis commits a smaller native lane selection budget
/// than the coherent global transaction cap, and routes one account to it. Returns the chain,
/// the clock key (routed to lane zero) and the routed account's key.
fn lane_chain() -> (CertifiedTestChain, KeyPair, KeyPair) {
    let user = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
    let account = AccountId::new(user.public_key().clone());
    let mut committee = (0x61..=0x64)
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
            SumeragiLaneMember {
                peer: PeerId::new(key.public_key().clone()),
                pop: iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap(),
            }
        })
        .collect::<Vec<_>>();
    committee.sort();
    let lane_params = SumeragiParameters {
        max_block_bytes: std::num::NonZeroU32::new(
            LANE_FIXTURE_LANE + LANE_BATCH_FRAMING_RESERVE_BYTES,
        )
        .unwrap(),
        ..Default::default()
    };
    let policy = SumeragiLanePolicy {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        anchor_freshness: 4,
        max_merge_blocks: 8,
        stall_window: 1000,
        lane_params,
        fixed: vec![SumeragiFixedLane {
            lane: LANE_FIXTURE_ID,
            dataspace: DataSpaceId::UNIVERSAL,
            committee,
        }],
        routes: vec![SumeragiLaneRoute {
            lane: LANE_FIXTURE_ID,
            account: Some(account.to_string()),
            instruction: None,
        }],
        autoscale: None,
    };
    let mut config = bounded_config(LANE_FIXTURE_GLOBAL);
    config
        .genesis_instructions
        .push(Register::account(Account::new(account)).into());
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.into_custom_parameter()));
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let clock = prepared.clock.clone();
    let mut chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    chain.commit_at(2_000, Vec::new());
    chain.commit_at(3_000, Vec::new());
    (chain, clock, user)
}

#[test]
fn proposer_selection_puts_the_chosen_keepalive_first_and_keeps_the_other_inputs_in_order() {
    use iroha_data_model::{
        events::time::{ExecutionTime, Schedule, TimeEventFilter},
        isi::chain::Keepalive,
        transaction::{FeePaymentIntent, TransactionBuilder},
        trigger::{
            Trigger,
            action::{Action, Repeats},
        },
    };
    use iroha_model_base::metadata::Metadata;
    use iroha_primitives::json::Json;

    let mut config = bounded_config(INCLUDABLE);
    let mut metadata = Metadata::default();
    metadata.insert(
        crate::smartcontracts::isi::triggers::progress::DECLARATION_KEY
            .parse()
            .unwrap(),
        Json::new(1_u32),
    );
    let action = Action::new(
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "tick".to_owned(),
        ))],
        Repeats::Exactly(1),
        AccountId::new(config.genesis_key.public_key().clone()),
        TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
            Duration::from_millis(2_000),
        ))),
    )
    .unwrap()
    .with_metadata(metadata);
    config
        .genesis_instructions
        .push(Register::trigger(Trigger::new("tick".parse().unwrap(), action)).into());
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let signer = prepared.clock.clone();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let (clock, time) = TimeSource::new_mock(Duration::from_millis(2_000));
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    let mut submitted = Vec::new();
    for place in 0..3 {
        let signed = if place == 2 {
            let keeper = KeyPair::try_from_seed(vec![0x61; 32], Algorithm::Ed25519).unwrap();
            TransactionBuilder::new_with_time_source(
                chain.network_id(),
                AccountId::new(keeper.public_key().clone()),
                &time,
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Keepalive {}])
            .sign(keeper.private_key())
        } else {
            sized(&chain, &signer, 4_096, 2_000 + place)
        };
        let accepted = AcceptedTransaction::accept_with_time_source(
            signed,
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
                Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &time,
        )
        .unwrap();
        submitted.push(accepted.hash_as_entrypoint());
        queue.push(accepted, chain.state().view()).unwrap();
        clock.advance(Duration::from_millis(1));
    }
    let view = chain.state().view();
    let arrived: Vec<_> = queue
        .pending_input_window(&view, MAX_QUEUE_SCAN, 1)
        .unwrap()
        .keepalive_candidates()
        .map(|input| input.hash_as_entrypoint())
        .collect();
    assert_eq!(arrived, submitted, "the Keepalive arrived last");
    let selected: Vec<_> = select(
        &view,
        &queue,
        INCLUDABLE as usize,
        &MergeProposal::default(),
        time.now(),
    )
    .unwrap()
    .iter()
    .map(AcceptedTransaction::hash_as_entrypoint)
    .collect();
    assert_eq!(selected, [submitted[2], submitted[0], submitted[1]]);
}

#[test]
fn proposer_clock_selection_retains_future_signed_inputs_until_the_exact_time() {
    let (chain, signer) = chain();
    let (clock, time) = TimeSource::new_mock(Duration::from_millis(3_000));
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    let due = sized(&chain, &signer, 4_096, 3_000);
    let future = sized(&chain, &signer, 4_096, 3_001);
    for original in [&future, &due] {
        let accepted = AcceptedTransaction::accept_with_time_source(
            original.clone(),
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &time,
        )
        .unwrap();
        queue.push(accepted, chain.state().view()).unwrap();
        if queue.queued_len() == 1 {
            assert!(
                matches!(
                    select(
                        &chain.state().view(),
                        &queue,
                        INCLUDABLE as usize,
                        &MergeProposal::default(),
                        time.now(),
                    ),
                    Err(PayloadError::ClockAhead)
                ),
                "global proposer must leave future signed input queued"
            );
        }
    }
    let selected = select(
        &chain.state().view(),
        &queue,
        INCLUDABLE as usize,
        &MergeProposal::default(),
        time.now(),
    )
    .unwrap();
    assert_eq!(
        selected.len(),
        1,
        "global proposer must leave future signed input queued"
    );
    assert_eq!(selected[0].hash_as_entrypoint(), due.hash_as_entrypoint());
    assert_eq!(queue.queued_len(), 2);
    clock.advance(Duration::from_millis(1));
    let selected = select(
        &chain.state().view(),
        &queue,
        INCLUDABLE as usize,
        &MergeProposal::default(),
        time.now(),
    )
    .unwrap();
    assert_eq!(selected.len(), 2);
    assert!(
        selected
            .iter()
            .any(|input| input.hash_as_entrypoint() == future.hash_as_entrypoint())
    );
    assert_eq!(
        queue.queued_len(),
        2,
        "selection does not consume original queue custody"
    );
    clock.rewind(Duration::from_millis(1));
    assert_eq!(
        select(
            &chain.state().view(),
            &queue,
            INCLUDABLE as usize,
            &MergeProposal::default(),
            time.now()
        )
        .unwrap()
        .len(),
        1
    );
}

#[test]
fn lane_proposer_clock_selection_preserves_future_inputs_and_resumes_after_advance() {
    use crate::sumeragi::lanes::executor::LaneSelectionError;
    let (chain, _, signer) = lane_chain();
    let (clock, time) = TimeSource::new_mock(Duration::from_millis(3_000));
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    let future = sized(&chain, &signer, 4_096, 3_001);
    let accepted = AcceptedTransaction::accept_with_time_source(
        future.clone(),
        &chain.network_id(),
        Duration::from_secs(1),
        chain.state().view().world().parameters().transaction(),
        &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::Secp256k1,
        ])
        .expect("explicit current admission fixture policy"),
        &time,
    )
    .unwrap();
    queue.push(accepted, chain.state().view()).unwrap();
    let source = QueueLaneTransactions::new(
        chain
            .state()
            .world_view()
            .sumeragi_lanes()
            .lane(LANE_FIXTURE_ID)
            .unwrap(),
        queue.clone(),
        chain.state().clone(),
        time,
    );
    let height = chain.height() + 1;
    let skip = std::collections::BTreeSet::new();
    assert!(
        matches!(
            source.candidates(
                height,
                LANE_FIXTURE_LANE as usize,
                &skip,
                &chain.state().ivm_execution_budget()
            ),
            Err(LaneSelectionError::ClockAhead)
        ),
        "lane proposer must leave future signed input queued"
    );
    assert_eq!(queue.queued_len(), 1);
    clock.advance(Duration::from_millis(1));
    let selected = source
        .candidates(
            height,
            LANE_FIXTURE_LANE as usize,
            &skip,
            &chain.state().ivm_execution_budget(),
        )
        .unwrap()
        .0;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].hash(), future.hash_as_entrypoint());
    assert_eq!(queue.queued_len(), 1);
    clock.rewind(Duration::from_millis(1));
    assert!(matches!(
        source.candidates(
            height,
            LANE_FIXTURE_LANE as usize,
            &skip,
            &chain.state().ivm_execution_budget()
        ),
        Err(LaneSelectionError::ClockAhead)
    ));
}

/// Admission uses the coherent transaction cap on either route. The lane proposer obeys
/// its smaller budget: it carries the exact lane maximum and skips a queued cap-valid input
/// one byte larger. Such an input remains eligible for later global rescue.
#[test]
fn lane_routed_transaction_is_admitted_and_selected_within_its_lane_budget() {
    let (chain, clock, user) = lane_chain();
    let global = u64::from(LANE_FIXTURE_GLOBAL);
    {
        let view = chain.state().view();
        let record = view
            .world()
            .sumeragi_lanes()
            .lane(LANE_FIXTURE_ID)
            .expect("the signed policy creates the fixed lane");
        assert!(record.admits_anchor(chain.height()));
        let lane_payload = record.params.max_block_bytes;
        assert_eq!(
            lane_payload.get(),
            LANE_FIXTURE_LANE + LANE_BATCH_FRAMING_RESERVE_BYTES
        );
        let parameters = view.world().parameters();
        assert_eq!(
            parameters.max_includable_transaction_bytes(TransactionInclusionRoute::Global),
            global
        );
        assert_eq!(
            parameters.max_includable_transaction_bytes(TransactionInclusionRoute::NativeLane {
                max_block_bytes: lane_payload,
            }),
            global
        );
    }
    let (_, time) = TimeSource::new_mock(Duration::from_millis(3_001));
    let accept = |transaction: SignedTransaction| {
        AcceptedTransaction::accept_with_time_source(
            transaction,
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
            &time,
        )
        .expect("within the transaction cap")
    };
    let height = chain.height() + 1;
    let admission = |accepted: &AcceptedTransaction<'static>| {
        let view = chain.state().view();
        check_includable_transaction(
            view.world(),
            &view.nexus().dataspace_catalog,
            view.authenticated_query_ledger_time_ms().unwrap_or(0),
            height,
            accepted,
        )
    };
    // All these lane inputs fit the committed cap; the first exceeds only a residual budget.
    let above_residual = accept(sized(&chain, &user, RESIDUAL_GLOBAL_BUDGET + 1, 3_000));
    let at_lane = accept(sized_lane_carrier(&chain, &user, LANE_FIXTURE_LANE, 3_000));
    let over_lane = accept(sized_lane_carrier(
        &chain,
        &user,
        LANE_FIXTURE_LANE + 1,
        3_000,
    ));
    // The committed transaction cap is inclusive on both routes, with exact +1 refusal.
    let at_global = accept(sized(&chain, &clock, LANE_FIXTURE_GLOBAL, 3_000));
    let at_cap_lane = accept(sized(&chain, &user, LANE_FIXTURE_GLOBAL, 3_000));
    for key in [&clock, &user] {
        assert_cap_rejected(
            &chain,
            &sized(&chain, key, LANE_FIXTURE_GLOBAL + 1, 3_000),
            LANE_FIXTURE_GLOBAL,
        );
    }
    {
        let view = chain.state().view();
        let routing = super::super::lanes::routing::RoutingSnapshot::of(&view).unwrap();
        let inputs = routing.inputs(view.world());
        for routed in [&above_residual, &at_lane, &over_lane, &at_cap_lane] {
            assert_eq!(inputs.route(routed, height).unwrap(), Some(LANE_FIXTURE_ID));
        }
        assert_eq!(inputs.route(&at_global, height).unwrap(), Some(GLOBAL_LANE));
    }
    for accepted in [
        &above_residual,
        &at_lane,
        &over_lane,
        &at_cap_lane,
        &at_global,
    ] {
        assert_eq!(admission(accepted).unwrap(), ());
    }

    // Queue custody retains valid inputs even when the lane alone cannot carry them.
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    assert_eq!(queue.queued_len(), 0);
    queue
        .push(over_lane.clone(), chain.state().view())
        .expect("global rescue can carry it");
    queue
        .push(at_lane.clone(), chain.state().view())
        .expect("the lane budget itself is includable on the lane route");
    assert_eq!(queue.queued_len(), 2);

    // The lane's proposer reads the queue with the budget its builder passes: the committed
    // lane payload limit less the batch framing reserve. One byte less cannot carry it.
    let source = QueueLaneTransactions::new(
        chain
            .state()
            .world_view()
            .sumeragi_lanes()
            .lane(LANE_FIXTURE_ID)
            .unwrap(),
        Arc::clone(&queue),
        Arc::clone(chain.state()),
        time.clone(),
    );
    let budget = usize::try_from(LANE_FIXTURE_LANE).unwrap();
    let skip = std::collections::BTreeSet::new();
    let selected = source
        .candidates(height, budget, &skip, &chain.state().ivm_execution_budget())
        .unwrap()
        .0;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].hash(), at_lane.hash_as_entrypoint());
    assert!(
        source
            .candidates(
                height,
                budget - 1,
                &skip,
                &chain.state().ivm_execution_budget()
            )
            .unwrap()
            .0
            .is_empty()
    );
    // The global proposer leaves fresh lane inputs to their lane even with enough capacity.
    assert!(
        select(
            &chain.state().view(),
            &queue,
            usize::try_from(LANE_FIXTURE_GLOBAL).unwrap(),
            &MergeProposal::default(),
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .is_empty()
    );
}

/// A queue that admitted `transactions` in this order.
fn queue_of(chain: &CertifiedTestChain, transactions: &[SignedTransaction]) -> Arc<Queue> {
    let (_, time) = TimeSource::new_mock(Duration::from_millis(3_000));
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    let view = chain.state().view();
    for original in transactions {
        let accepted = AcceptedTransaction::accept_with_time_source(
            original.clone(),
            &chain.network_id(),
            Duration::from_secs(1),
            view.world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &time,
        )
        .unwrap();
        queue.push(accepted, chain.state().view()).unwrap();
    }
    queue
}

/// Which of the queued `transactions` the next proposal selects, in its order.
fn selected_from(
    chain: &CertifiedTestChain,
    queue: &Arc<Queue>,
    transactions: &[SignedTransaction],
) -> Vec<usize> {
    let view = chain.state().view();
    assert_eq!(
        view.world()
            .privacy_consensus_policy()
            .current_limits
            .max_actions_per_block,
        2
    );
    select(
        &view,
        queue,
        INCLUDABLE as usize,
        &MergeProposal::default(),
        Duration::from_millis(3_000),
    )
    .unwrap()
    .iter()
    .map(|input| {
        transactions
            .iter()
            .position(|original| original.hash_as_entrypoint() == input.hash_as_entrypoint())
            .expect("selected from the queue")
    })
    .collect()
}

/// A third private payment would fail in the block and still pay its fees.
#[test]
fn a_private_payment_beyond_the_block_limit_waits_for_the_next_block() {
    let (mut chain, signer) = chain();
    // This chain is founded without Ironwood and its queue refuses the newer payment. The
    // proposer counts both with one function.
    let (payment, _, _) = crate::runtime::catalog::tests::privacy_resolution_instructions();
    let ordinary = || InstructionBox::from(Log::new(Level::DEBUG, "ordinary".to_owned()));
    let mut batch = iroha_data_model::transaction::TransactionBuilder::new(
        chain.network_id(),
        iroha_data_model::account::AccountId::new(signer.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable_batch([payment.clone()]);
    batch.set_creation_time(Duration::from_millis(2_003));
    let transactions = [
        chain.sign(&signer, [payment.clone()], 2_001),
        // More payments than a transaction may hold. It fails in every block, so it must not
        // wait for ever.
        chain.sign(&signer, vec![payment.clone(); 3], 2_002),
        batch.sign(signer.private_key()),
        chain.sign(&signer, [ordinary()], 2_004),
        chain.sign(&signer, [ordinary(), payment], 2_005),
    ];
    let queue = queue_of(&chain, &transactions);
    let first = selected_from(&chain, &queue, &transactions);
    assert_eq!(first, [0, 1, 3]);
    let committed = chain.commit(
        first
            .into_iter()
            .map(|index| transactions[index].clone())
            .collect(),
    );
    assert!(committed[2], "the ordinary transaction");
    assert_eq!(selected_from(&chain, &queue, &transactions), [2, 4]);
}

/// Waiting payments share the queue with everybody, so only a bounded amount of them may wait.
#[test]
fn a_flood_of_private_payments_neither_stays_queued_nor_hides_ordinary_work() {
    let (chain, signer) = chain();
    let (payment, _, _) = crate::runtime::catalog::tests::privacy_resolution_instructions();
    let log = |bytes: usize| InstructionBox::from(Log::new(Level::DEBUG, "x".repeat(bytes)));
    let mut transactions: Vec<_> = (2_001..2_017)
        .map(|created_ms| chain.sign(&signer, [payment.clone(), log(100_000)], created_ms))
        .collect();
    let payments = transactions.len();
    transactions.push(chain.sign(&signer, [log(1)], 2_017));
    let queue = queue_of(&chain, &transactions);
    let selected = selected_from(&chain, &queue, &transactions);
    let waiting = transactions.len() - selected.len();
    let bytes = framed_len(&transactions[0]);
    assert!(waiting * bytes <= MAX_WAITING_PRIVATE_BYTES);
    assert!((waiting + 2) * bytes > MAX_WAITING_PRIVATE_BYTES);
    // The block has room for two, the oldest others wait, and the rest goes in to fail and pay.
    assert!(2 + waiting < payments, "the flood exceeds the bound");
    let expected: Vec<_> = (0..2).chain(2 + waiting..=payments).collect();
    assert_eq!(selected, expected);
}

#[test]
fn proposal_window_tracks_usable_slots_with_bounded_lookahead() {
    for slots in [0, 1, 11, 2_048, 4_096] {
        assert_eq!(queue_scan_limit(slots).get(), 4_096);
    }
    for slots in [4_097, 20_000, MAX_QUEUE_SCAN.get()] {
        assert_eq!(queue_scan_limit(slots).get(), slots);
    }
    assert_eq!(queue_scan_limit(usize::MAX), MAX_QUEUE_SCAN);
}

fn populated_queue(
    chain: &CertifiedTestChain,
    clock: &KeyPair,
    count: usize,
    config: iroha_config::parameters::actual::Queue,
) -> Arc<Queue> {
    let messages = (0..count).map(|index| format!("network input {index}"));
    let queue = queue_of_logs(chain, clock, messages, config);
    assert_eq!(queue.queued_len(), count);
    queue
}

/// A queue that admitted one transaction with one `Log` for each of `messages`.
fn queue_of_logs(
    chain: &CertifiedTestChain,
    clock: &KeyPair,
    messages: impl IntoIterator<Item = String>,
    config: iroha_config::parameters::actual::Queue,
) -> Arc<Queue> {
    let (_, time) = TimeSource::new_mock(Duration::from_millis(1_501));
    let queue = Arc::new(Queue::test(config, &time));
    for message in messages {
        let transaction = chain.sign(
            clock,
            [InstructionBox::from(Log::new(Level::DEBUG, message))],
            1_500,
        );
        let accepted = AcceptedTransaction::accept_with_time_source(
            transaction,
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
            &time,
        )
        .expect("a small transaction is accepted");
        queue
            .push(accepted, chain.state().view())
            .expect("a small transaction is admitted");
    }
    queue
}

/// A transaction that would find too little gas left waits for the next block. Selecting it
/// would commit it as a failure, which the last assertion shows.
#[test]
fn a_transaction_beyond_the_block_gas_waits_instead_of_failing() {
    use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
    let messages = ["a", "b", "c"].map(|message| message.repeat(20_000));
    let gas = crate::gas::meter_instruction(
        &Log::new(Level::DEBUG, messages[0].clone()).into(),
        &crate::gas::DEFAULT_ZK_GAS,
    )
    .expect("a log is priced from its bytes");
    let limit = 2 * gas + gas / 2;
    let mut config = bounded_config(INCLUDABLE);
    config
        .genesis_parameters
        .push(Parameter::Custom(CustomParameter::new(
            CustomParameterId::new("ivm_gas_limit_per_block".parse().unwrap()),
            iroha_primitives::json::Json::new(limit),
        )));
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let clock = prepared.clock.clone();
    let mut chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    assert_eq!(
        crate::state::gas_limit_from_parameters(chain.state().view().world().parameters()),
        limit
    );
    let queue = queue_of_logs(&chain, &clock, messages, Default::default());
    let signed =
        |transaction: &AcceptedTransaction<'_>| transaction.external().expect("signed").clone();
    let all: Vec<_> = queue
        .bounded_pending_inputs(&chain.state().view(), NonZeroUsize::new(3).unwrap())
        .unwrap()
        .iter()
        .map(|transaction| signed(transaction.as_accepted()))
        .collect();
    let selected: Vec<_> = select(
        &chain.state().view(),
        &queue,
        usize::try_from(INCLUDABLE).unwrap(),
        &MergeProposal::default(),
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap()
    .iter()
    .map(signed)
    .collect();
    assert_eq!(selected, all[..2]);
    assert_eq!(chain.commit(all), [true, true, false]);
}

/// Native work that not even an empty block could hold is refused, not queued until it expires.
#[test]
fn a_transaction_above_the_block_gas_is_not_admitted() {
    use iroha_data_model::parameter::{CustomParameter, CustomParameterId};
    let mut config = bounded_config(INCLUDABLE);
    config
        .genesis_parameters
        .push(Parameter::Custom(CustomParameter::new(
            CustomParameterId::new("ivm_gas_limit_per_block".parse().unwrap()),
            iroha_primitives::json::Json::new(20_000_u64),
        )));
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let clock = prepared.clock.clone();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(1_501));
    let queue = Arc::new(Queue::test(Default::default(), &time));
    for (bytes, admitted) in [(10_000, true), (30_000, false)] {
        let transaction = AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(chain.sign(
            &clock,
            [InstructionBox::from(Log::new(
                Level::DEBUG,
                "x".repeat(bytes),
            ))],
            1_500,
        )));
        let outcome = queue.push(transaction, chain.state().view());
        assert_eq!(outcome.is_ok(), admitted, "{bytes}: {outcome:?}");
        if let Err(refused) = outcome {
            assert!(
                matches!(
                    &refused.err,
                    crate::queue::Error::NexusFeeAdmissionRejected {
                        code: iroha_data_model::nexus::FeeRejectionCode::InvalidGasLimit,
                        reason,
                    } if reason.contains("a block holds 20000")
                ),
                "{:?}",
                refused.err
            );
        }
    }
}

/// A funded payer and a single admission window. Its first chunk is one millisecond
/// newer than the tail so one proposer clock reading can force a continuation.
fn transfer_window() -> (CertifiedTestChain, Arc<Queue>, AcceptedTransaction<'static>) {
    use crate::{
        queue::SELECTION_FENCE_CHUNK,
        sumeragi::test_chain::native_payment::{asset, recipient},
    };
    use iroha_data_model::{
        asset::{AssetBalancePolicy, AssetDefinition, AssetId},
        domain::Domain,
        isi::{Mint, Transfer},
    };
    use iroha_model_base::domain::DomainId;

    let mut config = TestChainConfig::new(World::new(), 10_000);
    let signer = config.genesis_key.clone();
    let source = AssetId::of(asset("cash"), AccountId::new(signer.public_key().clone()));
    let destination = recipient();
    config.genesis_instructions.extend([
        Register::account(Account::new(destination.clone())).into(),
        Register::domain(Domain::new(
            DomainId::try_new("nativeproof", "universal").unwrap(),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            asset("cash"),
            "Transfer window",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Mint::asset_quantity(100_000_u32, source.clone()).into(),
    ]);
    let chain = CertifiedTestChain::start(config).unwrap();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(10_101));
    let count = SELECTION_FENCE_CHUNK + 3;
    let capacity = NonZeroUsize::new(count + 1).unwrap();
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue {
            capacity,
            capacity_per_user: capacity,
            ..Default::default()
        },
        &time,
    ));
    let crypto = iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
        Algorithm::Ed25519,
        Algorithm::Secp256k1,
    ])
    .unwrap();
    let accept = |instruction: InstructionBox, created_ms| {
        AcceptedTransaction::accept_with_time_source(
            chain.sign(&signer, [instruction], created_ms),
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &crypto,
            &time,
        )
        .unwrap()
    };
    for index in 0..count {
        let created_ms = if index < SELECTION_FENCE_CHUNK {
            10_101
        } else {
            10_100
        };
        let transfer = Transfer::asset_quantity(
            source.clone(),
            u32::try_from(index + 1).unwrap(),
            destination.clone(),
        );
        queue
            .push(accept(transfer.into(), created_ms), chain.state().view())
            .unwrap();
    }
    let log = accept(Log::new(Level::DEBUG, "mixed tail".into()).into(), 10_100);
    (chain, queue, log)
}

#[test]
fn transfer_window_stops_on_demand_and_keeps_original_leases_and_wire() {
    use crate::queue::{QueuedTransaction, SELECTION_FENCE_CHUNK};
    let (chain, queue, log) = transfer_window();
    let state = chain.state();
    let view = state.view();
    let all = queue.bounded_pending_inputs(&view, MAX_QUEUE_SCAN).unwrap();
    assert_eq!(all.len(), SELECTION_FENCE_CHUNK + 3);
    let merges = MergeProposal::default();
    let select_one = |bytes, ms| {
        select_with_input_limit(&view, &queue, bytes, 1, &merges, Duration::from_millis(ms))
    };
    let selection = queue
        .begin_pending_payload_selection(state, state.state_view_generation())
        .unwrap();
    let mut fresh = select_one(INCLUDABLE as usize, 10_101).unwrap();
    assert_eq!((fresh.inspected, fresh.candidates), (1, 1));
    assert_eq!(fresh.transactions.len(), 1);
    assert!(QueuedTransaction::ptr_eq(&fresh.transactions[0], &all[0]));
    queue.assert_payload_mutation_fence_released_for_test();
    let parent = view.latest_block().unwrap().unwrap();
    let assembly = Assembly {
        parent: &parent,
        view: 0,
        cadence: Duration::from_millis(1),
        proposed_time: Duration::from_millis(10_101),
    };
    recheck_progress_for_proposal(
        &view,
        assembly,
        &mut fresh.transactions,
        &merges,
        assembly.proposed_time,
    )
    .unwrap();
    let lease = queue
        .capture_pending_payload_lease(
            state,
            selection,
            &view,
            &fresh.transactions,
            &state.ivm_execution_budget(),
        )
        .unwrap()
        .unwrap();
    assert!(queue.pending_payload_lease_is_current(state, &view, &lease));
    let proposed =
        assemble_with_parent_service(state, assembly, &fresh.transactions, &merges, None, true)
            .unwrap();
    let owned = assemble(state, assembly, std::slice::from_ref(all[0].as_accepted())).unwrap();
    assert_eq!(
        proposed.encode_wire().unwrap(),
        owned.encode_wire().unwrap()
    );

    // Metered contexts retain the original exhaustive visit.
    let metered = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(65_536, 1 << 20, 1 << 20, 1 << 24, 128),
        || {
            queue
                .pending_input_window(&view, MAX_QUEUE_SCAN, 1)
                .unwrap()
                .candidates()
        },
    );
    assert_eq!(metered, all.len());
    let due = select_one(INCLUDABLE as usize, 10_100).unwrap();
    assert_eq!(
        (due.inspected, due.candidates),
        (SELECTION_FENCE_CHUNK + 1, SELECTION_FENCE_CHUNK + 1)
    );
    assert!(QueuedTransaction::ptr_eq(
        &due.transactions[0],
        &all[SELECTION_FENCE_CHUNK]
    ));
    assert!(matches!(
        select_one(INCLUDABLE as usize, 10_099),
        Err(PayloadError::ClockAhead)
    ));
    let small = select_one(0, 10_101).unwrap();
    assert!(small.transactions.is_empty());
    assert_eq!((small.inspected, small.byte_skips), (all.len(), all.len()));

    // A single unrelated last input forces eager treatment of the entire window.
    queue.push(log, state.view()).unwrap();
    let suffix = queue.bounded_pending_inputs(&view, MAX_QUEUE_SCAN).unwrap();
    assert_eq!(suffix.len(), 1);
    let mixed = select_one(INCLUDABLE as usize, 10_101).unwrap();
    assert_eq!((mixed.inspected, mixed.candidates), (1, all.len() + 1));
    assert!(QueuedTransaction::ptr_eq(&mixed.transactions[0], &all[0]));
}

#[test]
fn transfer_window_only_materializes_the_requested_prefix_then_refills_on_demand() {
    use crate::queue::{QueuedTransaction, SELECTION_FENCE_CHUNK};
    let (chain, queue, _) = transfer_window();
    let view = chain.state().view();
    let all = queue.bounded_pending_inputs(&view, MAX_QUEUE_SCAN).unwrap();
    assert_eq!(all.len(), SELECTION_FENCE_CHUNK + 3);
    for slots in [
        1,
        SELECTION_FENCE_CHUNK - 1,
        SELECTION_FENCE_CHUNK,
        SELECTION_FENCE_CHUNK + 1,
        all.len(),
        all.len() + 1,
    ] {
        let mut window = queue
            .pending_input_window(&view, MAX_QUEUE_SCAN, slots)
            .unwrap();
        let mut resolved = slots.min(all.len());
        assert_eq!(window.candidates(), resolved);
        for (index, original) in all.iter().enumerate() {
            if index == resolved {
                resolved = (resolved + SELECTION_FENCE_CHUNK).min(all.len());
            }
            let next = window.next_candidate().unwrap().unwrap();
            assert!(QueuedTransaction::ptr_eq(&next, original));
            assert_eq!(window.candidates(), resolved);
        }
        assert!(window.next_candidate().unwrap().is_none());
        queue.assert_payload_mutation_fence_released_for_test();
    }
}

#[test]
fn transfer_window_refill_rejects_readmission_and_queue_quarantine() {
    use crate::queue::SELECTION_FENCE_CHUNK;
    let (chain, queue, log) = transfer_window();
    let view = chain.state().view();
    let all = queue.bounded_pending_inputs(&view, MAX_QUEUE_SCAN).unwrap();
    let at_boundary = |slots| {
        let mut window = queue
            .pending_input_window(&view, MAX_QUEUE_SCAN, slots)
            .unwrap();
        assert_eq!(window.candidates(), slots);
        for original in &all[..slots] {
            let candidate = window.next_candidate().unwrap().unwrap();
            assert_eq!(
                candidate.hash_as_entrypoint(),
                original.hash_as_entrypoint()
            );
        }
        queue.assert_payload_mutation_fence_released_for_test();
        window
    };
    let mut stale = at_boundary(SELECTION_FENCE_CHUNK);
    let mut partial = at_boundary(1);
    let mut quarantined = at_boundary(SELECTION_FENCE_CHUNK);
    let mut partial_quarantined = at_boundary(1);
    queue.clear_all();
    let readmitted = all[SELECTION_FENCE_CHUNK].as_accepted().clone();
    queue.push(readmitted, chain.state().view()).unwrap();
    queue.push(log, chain.state().view()).unwrap();
    assert!(stale.next_candidate().unwrap().is_none());
    assert!(partial.next_candidate().unwrap().is_none());
    assert_eq!(queue.queued_len(), 2);
    queue.clear_all();
    queue.enter_emergency_fast_startup().unwrap();
    assert!(quarantined.next_candidate().is_err());
    assert!(partial_quarantined.next_candidate().is_err());
    queue.assert_payload_mutation_fence_released_for_test();
}

/// Verify that a retry with just one resident past the cursor can still select
/// and lease a full window. The paid benchmark uses preselected inputs.
#[test]
#[ignore = "signs and admits 20,000 individual queue entries"]
fn one_second_proposer_selects_and_leases_a_full_window() {
    use iroha_config::parameters::defaults::queue as defaults;
    use iroha_data_model::parameter::system::BlockParameters;
    let inputs = BlockParameters::TRANSFER_ONE_SECOND_INPUTS;
    let count = inputs.get() as usize;
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_block_cadence_ms =
        std::num::NonZeroU64::new(BlockParameters::TRANSFER_ONE_SECOND_CADENCE_MS).unwrap();
    let block = BlockParameters::throughput_benchmark(inputs).unwrap();
    config
        .genesis_parameters
        .extend(block.parameters().map(Parameter::Block));
    let prepared = CertifiedTestChain::prepare(config).unwrap();
    let clock = prepared.clock.clone();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    let capacity = NonZeroUsize::new(defaults::TRANSFER_BENCHMARK_CAPACITY as usize).unwrap();
    let queue = populated_queue(
        &chain,
        &clock,
        count,
        iroha_config::parameters::actual::Queue {
            capacity,
            capacity_per_user: capacity,
            max_retained_bytes: std::num::NonZeroU64::new(u64::from(
                defaults::TRANSFER_BENCHMARK_RETAINED_BYTES,
            ))
            .unwrap(),
            ..Default::default()
        },
    );
    let state = chain.state();
    let view = state.view();
    let prior = queue
        .bounded_pending_inputs(&view, NonZeroUsize::new(count - 1).unwrap())
        .unwrap();
    assert_eq!(prior.len(), count - 1);
    let selection = queue
        .begin_pending_payload_selection(state, state.state_view_generation())
        .unwrap();
    let bytes = view.world().parameters().sumeragi().max_block_bytes().get()
        - BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES;
    let selected = select_with_input_limit(
        &view,
        &queue,
        bytes as usize,
        usize::MAX,
        &MergeProposal::default(),
        Duration::from_millis(2_000),
    )
    .unwrap()
    .transactions;
    assert_eq!(selected.len(), count);
    assert!(
        prior
            .iter()
            .zip(&selected)
            .all(|(old, new)| old.hash_as_entrypoint() == new.hash_as_entrypoint())
    );
    let tail = selected.last().unwrap().hash_as_entrypoint();
    assert!(prior.iter().all(|old| old.hash_as_entrypoint() != tail));
    let lease = queue
        .capture_pending_payload_lease(
            state,
            selection,
            &view,
            &selected,
            &state.ivm_execution_budget(),
        )
        .unwrap()
        .expect("selected inputs retain their original admissions");
    assert!(queue.pending_payload_lease_is_current(state, &view, &lease));
    assert_eq!(queue.queued_len(), count);
}

/// The largest number of its own transactions a global proposer puts in one block is the
/// smaller of `max_transactions` and the Network input cap of the committed FASTPQ source
/// policy (eleven under the default policies, not 512). Merged lane transactions reserve
/// their share of the same cap.
#[test]
fn proposer_selection_is_capped_by_the_fastpq_network_input_bound() {
    let (chain, clock) = chain();
    let cap = {
        let view = chain.state().view();
        let block = view.world().parameters().block();
        let cap = block
            .fastpq_source()
            .maximum_network_inputs(block.execution_output())
            .expect("the committed policies are valid");
        assert_eq!(cap, 11, "the default FASTPQ source policy");
        assert_eq!(block.max_transactions().get(), 512);
        usize::try_from(cap).unwrap()
    };
    let queue = populated_queue(&chain, &clock, cap + 2, Default::default());
    let budget = usize::try_from(INCLUDABLE).unwrap();
    // A prior scan leaves only one resident beyond the cursor. The original
    // FIFO still has enough eligible entries to fill all eleven global slots.
    let prefix = queue
        .bounded_pending_inputs(&chain.state().view(), NonZeroUsize::new(cap + 1).unwrap())
        .unwrap();
    // A full merge must leave the cursor on the last resident. The retry below
    // must still include that resident alongside the oldest eligible entries.
    let full = select_with_input_limit(
        &chain.state().view(),
        &queue,
        budget,
        usize::MAX,
        &MergeProposal {
            transactions: cap,
            ..MergeProposal::default()
        },
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap();
    assert_eq!((full.slots, full.candidates, full.inspected), (0, 0, 0));
    assert!(full.transactions.is_empty());
    let retry = select_with_input_limit(
        &chain.state().view(),
        &queue,
        budget,
        usize::MAX,
        &MergeProposal::default(),
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap();
    assert_eq!(prefix.len(), cap + 1);
    assert_eq!(retry.transactions.len(), cap);
    assert_eq!(retry.candidates, cap);
    assert_eq!(retry.inspected, cap);
    for (got, expected) in retry.transactions.iter().zip(&prefix).take(cap - 1) {
        assert!(crate::queue::QueuedTransaction::ptr_eq(got, expected));
    }
    assert!(prefix.iter().all(
        |tx| tx.hash_as_entrypoint() != retry.transactions.last().unwrap().hash_as_entrypoint()
    ));
    for (input_limit, merged, expected_fresh) in [(1, 0, 1), (4, 2, 2), (1, 3, 0)] {
        let fresh = select_with_input_limit(
            &chain.state().view(),
            &queue,
            budget,
            input_limit,
            &MergeProposal {
                transactions: merged,
                ..MergeProposal::default()
            },
            iroha_primitives::time::TimeSource::new_system().now(),
        )
        .unwrap();
        assert_eq!(fresh.transactions.len(), expected_fresh);
        for (selected, original) in fresh.transactions.iter().zip(&prefix) {
            assert!(crate::queue::QueuedTransaction::ptr_eq(selected, original));
        }
        assert_eq!(fresh.slots, expected_fresh);
        // An exhausted advisory limit also skips the FIFO entirely.
        let expected_candidates = if expected_fresh == 0 { 0 } else { cap + 2 };
        assert_eq!(fresh.candidates, expected_candidates);
        assert_eq!(fresh.inspected, expected_fresh);
        assert_eq!(fresh.byte_skips, 0);
        assert_eq!(fresh.bytes == 0, expected_fresh == 0);
        assert_eq!(queue.queued_len(), cap + 2);
    }
    let limited = select_with_input_limit(
        &chain.state().view(),
        &queue,
        0,
        usize::MAX,
        &MergeProposal::default(),
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap();
    assert_eq!(limited.slots, cap);
    assert_eq!(limited.inspected, cap + 2);
    assert_eq!(limited.byte_skips, limited.inspected);
    assert!(limited.transactions.is_empty());
    assert_eq!(
        select(
            &chain.state().view(),
            &queue,
            budget,
            &MergeProposal::default(),
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .len(),
        cap
    );
    assert_eq!(
        select(
            &chain.state().view(),
            &queue,
            budget,
            &MergeProposal {
                transactions: 3,
                ..MergeProposal::default()
            },
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .len(),
        cap - 3
    );
    assert!(
        select(
            &chain.state().view(),
            &queue,
            budget,
            &MergeProposal {
                transactions: cap,
                ..MergeProposal::default()
            },
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .is_empty()
    );
}

/// The global chain rescues an input whose lane has not carried it for `2A` global block
/// times, and only within the remaining global selection budget. Both inputs fit the
/// committed global cap; a budget reduced by other proposal contents can defer one until
/// another proposal leaves enough room. No valid policy admits an input above the full cap.
#[test]
fn global_rescue_carries_a_stalled_lane_transaction_only_within_the_global_budget() {
    let (mut chain, _clock, user) = lane_chain();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(3_001));
    let (within, above) = {
        let accept = |transaction: SignedTransaction| {
            AcceptedTransaction::accept_with_time_source(
                transaction,
                &chain.network_id(),
                Duration::from_secs(1),
                chain.state().view().world().parameters().transaction(),
                &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                    iroha_crypto::Algorithm::Ed25519,
                    iroha_crypto::Algorithm::Secp256k1,
                ])
                .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
                &time,
            )
            .expect("within the transaction cap")
        };
        (
            accept(sized(&chain, &user, RESIDUAL_GLOBAL_BUDGET, 3_000)),
            accept(sized(&chain, &user, RESIDUAL_GLOBAL_BUDGET + 1, 3_000)),
        )
    };
    let queue_of = |transactions: &[&AcceptedTransaction<'static>]| {
        let queue = Arc::new(Queue::test(
            iroha_config::parameters::actual::Queue::default(),
            &time,
        ));
        for transaction in transactions {
            queue
                .push((*transaction).clone(), chain.state().view())
                .expect("includable on the lane route at admission");
        }
        queue
    };
    let both = queue_of(&[&within, &above]);
    let only_above = queue_of(&[&above]);
    let budget = usize::try_from(RESIDUAL_GLOBAL_BUDGET).unwrap();
    // Fresh lane inputs are left to their lane.
    assert!(
        select(
            &chain.state().view(),
            &both,
            budget,
            &MergeProposal::default(),
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .is_empty()
    );

    // The lane carries neither input for more than `2A` global block times (A = 4 here).
    let cadence = chain
        .state()
        .view()
        .world()
        .parameters()
        .sumeragi()
        .block_cadence_ms
        .get();
    chain.commit_at(3_000 + 2 * 4 * cadence + 1_000, Vec::new());

    // The rescue takes the input the global budget carries and skips the larger one.
    let rescued = select(
        &chain.state().view(),
        &both,
        budget,
        &MergeProposal::default(),
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap();
    assert_eq!(rescued.len(), 1);
    assert_eq!(rescued[0].hash_as_entrypoint(), within.hash_as_entrypoint());
    // Its size alone keeps the larger input out: alone in the queue it is still skipped
    // within the global budget, and one more byte of budget would carry it.
    assert!(
        select(
            &chain.state().view(),
            &only_above,
            budget,
            &MergeProposal::default(),
            iroha_primitives::time::TimeSource::new_system().now()
        )
        .unwrap()
        .is_empty()
    );
    let carried = select(
        &chain.state().view(),
        &only_above,
        budget + 1,
        &MergeProposal::default(),
        iroha_primitives::time::TimeSource::new_system().now(),
    )
    .unwrap();
    assert_eq!(carried.len(), 1);
    assert_eq!(carried[0].hash_as_entrypoint(), above.hash_as_entrypoint());
}
