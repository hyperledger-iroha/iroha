// A private root executes contracts only through their exact address. Consensus gives raw IVM no
// route there, so queue admission refuses it with the reason execution would commit. Before, the
// transaction held its place in the queue until it expired, and the sender never learned why.

/// The current admission fixture on a private root.
fn private_root_admission_fixture() -> (State, TimeSource) {
    let mut world = world_with_test_domains();
    world
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            iroha_data_model::block::consensus::SumeragiRootScope::Dataspace {
                parent_network_id: iroha_data_model::NetworkId::from_genesis_hash(
                    HashOf::from_untyped_unchecked(Hash::new(b"raw-execution-parent")),
                ),
                dataspace_id: DataSpaceId::new((1_u64 << 40) + 23),
            },
        ))
        .expect("explicit private root metadata");
    let mut state = State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    install_single_validator_topology_for_queue_test(&mut state, 0xB7);
    let (_, time_source) = TimeSource::new_mock(Duration::default());
    (state, time_source)
}

fn accepted_raw_ivm(time_source: &TimeSource) -> AcceptedTransaction<'static> {
    let (_, program) = minimal_contract_bytes();
    let signed = TransactionBuilder::new_with_time_source(
        queue_test_network_id(),
        AccountId::new(ALICE_KEYPAIR.public_key().clone()),
        time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            NonZeroU64::new(50_000),
        ),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
    .sign(ALICE_KEYPAIR.private_key());
    try_accept_signed_queue_tx(signed, time_source).expect("raw IVM passes stateless admission")
}

fn accepted_ordinary_log(time_source: &TimeSource) -> AcceptedTransaction<'static> {
    try_accept_signed_queue_tx(resource_contract_signed_log(time_source, 64), time_source)
        .expect("an ordinary instruction passes stateless admission")
}

#[test]
fn private_root_refuses_raw_ivm_at_admission_and_keeps_nothing() {
    let (mut state, time) = private_root_admission_fixture();
    let queue = Queue::test(config_factory(), &time);
    let raw = accepted_raw_ivm(&time);
    register_accepted_tx_authority_for_queue_test(&mut state, &raw);
    let original = norito::encode_canonical(raw.external().unwrap()).unwrap();
    // A refused input leaves no identity behind, so the same bytes get the same answer again.
    for _ in 0..2 {
        let failure = queue
            .push(raw.clone(), state.view())
            .expect_err("a private root carries no raw IVM");
        assert!(
            matches!(failure.err, Error::AddressBoundExecutionRequired),
            "{:?}",
            failure.err
        );
        assert_eq!(
            failure.err.to_string(),
            crate::executor::root_scope::ADDRESS_BOUND_EXECUTION_REQUIRED,
            "admission and execution give the same reason"
        );
        assert_eq!(
            norito::encode_canonical(failure.tx.external().unwrap()).unwrap(),
            original,
            "the refusal returns the exact signed transaction"
        );
        assert_eq!((queue.active_len(), queue.queued_len()), (0, 0));
        assert!(queue.txs_per_user.is_empty());
        assert!(!queue.contains_entrypoint_hash(raw.hash_as_entrypoint()));
    }
    // This fixture authors no private fee asset, which a private root demands. So an ordinary
    // instruction passes the raw code check here and stops only at the later fee policy.
    let ordinary = queue
        .push(accepted_ordinary_log(&time), state.view())
        .expect_err("the fixture has no private fee policy");
    assert!(
        matches!(ordinary.err, Error::NexusFeeAdmissionConfigInvalid { .. }),
        "{:?}",
        ordinary.err
    );
}

#[test]
fn global_root_still_admits_raw_ivm() {
    let (mut state, time) = current_admission_queue_fixture();
    let queue = Queue::test(config_factory(), &time);
    let raw = accepted_raw_ivm(&time);
    register_accepted_tx_authority_for_queue_test(&mut state, &raw);
    queue
        .push(raw, state.view())
        .expect("only a private root requires an address");
    assert_eq!((queue.active_len(), queue.queued_len()), (1, 1));
}

#[test]
fn private_root_refuses_gossiped_raw_ivm_with_the_same_typed_error() {
    let (mut state, time) = private_root_admission_fixture();
    let queue = Queue::test(config_factory(), &time);
    let raw = accepted_raw_ivm(&time);
    register_accepted_tx_authority_for_queue_test(&mut state, &raw);
    let hash = raw.hash_as_entrypoint();
    let plan = queue
        .route_plan_with_state(&raw, &state)
        .expect("the queue's own routing resolves raw IVM, which is why admission must decide");
    let admitted = queue.admit_gossip_with_state(raw, &state, &plan, None);
    assert!(
        matches!(
            &admitted,
            GossipAdmission::Pushed(Err(failure))
                if matches!(failure.err, Error::AddressBoundExecutionRequired)
        ),
        "{admitted:?}"
    );
    assert!(!queue.contains_entrypoint_hash(hash));
}

/// A root scope this node could not read is no verdict: raw IVM is deferred with the original
/// local refusal, and the same bytes get their answer once the read completes. Ordinary
/// instructions never ask for the scope here.
#[test]
fn unread_root_scope_defers_raw_ivm_and_leaves_ordinary_instructions_alone() {
    let (state, time) = private_root_admission_fixture();
    let raw = accepted_raw_ivm(&time);
    let ordinary = accepted_ordinary_log(&time);
    let view = state.view();
    let mut access = EagerAdmissionStateAccess::new(&view, 1, view.query_ledger_time_ms());
    let refusing = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    let original = norito::with_decode_limits_scope(refusing, || {
        access.requires_address_bound_execution(&raw)
    })
    .expect_err("an unfinished scope read is not a verdict");
    assert!(original.decode_refusal().is_some());
    assert!(
        !norito::with_decode_limits_scope(refusing, || {
            access.requires_address_bound_execution(&ordinary)
        })
        .expect("ordinary instructions read no scope")
    );
    assert!(
        access
            .requires_address_bound_execution(&raw)
            .expect("the retry completes")
    );
}
