// No profile of this release admits proved IVM execution: queue admission refuses
// `Executable::IvmProved` before any State-dependent check, so honest proposers never carry
// an envelope that could only commit the fixed rejection.

fn accepted_ivm_proved(
    time_source: &TimeSource,
    overlay: Vec<InstructionBox>,
) -> AcceptedTransaction<'static> {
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
    .with_executable(Executable::IvmProved(
        iroha_data_model::transaction::IvmProved {
            bytecode: IvmBytecode::from_compiled(program),
            overlay: overlay.into(),
            events_commitment: Hash::new(b"queue-proved-events"),
            gas_policy_commitment: Hash::new(b"queue-proved-gas-policy"),
        },
    ))
    .sign(ALICE_KEYPAIR.private_key());
    // The shared stateless admission blocks use admits the carrier.
    try_accept_signed_queue_tx(signed, time_source)
        .expect("a carrier-free IvmProved passes stateless admission")
}

#[test]
fn queue_refuses_ivm_proved_before_runtime_payload_and_fee_checks() {
    let (mut state, time) = current_admission_queue_fixture();
    let queue = Queue::test(config_factory(), &time);
    let (_, ironwood_only, _) = crate::runtime::catalog::tests::privacy_resolution_instructions();
    // An empty overlay and one whose instruction the Ironwood payload check would refuse get
    // the same verdict: the refusal precedes every check that reads the overlay or State.
    for overlay in [Vec::new(), vec![ironwood_only]] {
        let refused = accepted_ivm_proved(&time, overlay);
        register_accepted_tx_authority_for_queue_test(&mut state, &refused);
        let original = norito::encode_canonical(refused.external().unwrap()).unwrap();
        let failure = queue
            .push(refused, state.view())
            .expect_err("proved IVM execution is refused before queue custody");
        assert!(
            matches!(failure.err, Error::ProvedExecutionUnavailable),
            "{:?}",
            failure.err
        );
        assert_eq!(
            failure.err.to_string(),
            "No profile of this release admits proved IVM execution"
        );
        assert_eq!(
            norito::encode_canonical(failure.tx.external().unwrap()).unwrap(),
            original,
            "the refusal returns the exact signed transaction"
        );
        assert_eq!((queue.active_len(), queue.queued_len()), (0, 0));
        assert!(queue.txs_per_user.is_empty());
    }
    let admitted = accepted_tx_by_someone(&time);
    queue
        .push(admitted, state.view())
        .expect("ordinary instructions are still admitted");
    assert_eq!((queue.active_len(), queue.queued_len()), (1, 1));
}

#[test]
fn gossip_admission_refuses_ivm_proved_with_the_same_typed_error() {
    let fixture = view_counting_gossip_fixture();
    let tx = accepted_ivm_proved(&fixture.time_source, Vec::new());
    let hash = tx.hash_as_entrypoint();
    let admitted = fixture.queue.admit_gossip_with_state(
        tx,
        &fixture.state,
        &single_default_plan(),
        SubmissionOrigin::Unattributed,
    );
    assert!(
        matches!(
            &admitted,
            GossipAdmission::Pushed(Err(failure))
                if matches!(failure.err, Error::ProvedExecutionUnavailable)
        ),
        "{admitted:?}"
    );
    assert!(!fixture.queue.contains_entrypoint_hash(hash));
}
