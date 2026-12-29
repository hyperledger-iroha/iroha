#[test]
fn inflight_cull_clears_removed_hash_marker_on_drop() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let mut cfg = config_factory();
    cfg.transaction_time_to_live = Duration::from_millis(1);
    cfg.expired_cull_interval = Duration::from_millis(1);

    let queue = Arc::new(Queue::test(cfg, &time_source));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("pop should return a transaction guard");
    assert!(expired.is_empty());

    time_handle.advance(Duration::from_millis(2));
    let culled = queue.cull_expired_entries_if_due();
    assert_eq!(culled, 1, "expired in-flight tx should be culled");
    assert_eq!(
        queue.active_len(),
        0,
        "active count reflects the culled in-flight entry"
    );
    assert!(
        !queue.removed_hashes.is_empty(),
        "removed hash marker should be set after cull"
    );

    drop(guard);
    assert!(
        queue.removed_hashes.is_empty(),
        "removed hash marker should be cleared on guard drop"
    );
}

#[tokio::test]
async fn concurrent_stress_test() {
    let max_txs_in_block = nonzero!(10_usize);
    let state = shared_test_state();

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Arc::new(Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(100),
            capacity: 100_000_000.try_into().unwrap(),
            ..Config::default()
        },
        &time_source,
    ));

    let start_time = std::time::Instant::now();
    let run_for = Duration::from_secs(5);

    let push_handles: Vec<_> = (0..4)
        .map(|_| {
            let queue_arc_clone = Arc::clone(&queue);
            let state = state.clone();
            let time_source = time_source.clone();
            thread::spawn(move || {
                while start_time.elapsed() < run_for {
                    let tx = accepted_tx_by_someone(&time_source);
                    match queue_arc_clone.push(tx, state.view()) {
                        Ok(())
                        | Err(Failure {
                            err: Error::Full | Error::MaximumTransactionsPerUser,
                            ..
                        }) => (),
                        Err(Failure { err, .. }) => panic!("{err}"),
                    }
                }
            })
        })
        .collect();

    // Spawn a thread where we get_transactions_for_block and add them to state
    let get_txs_handle = {
        let queue = Arc::clone(&queue);
        let state = Arc::clone(&state);

        thread::spawn(move || {
            let mut height = nonzero!(1usize);
            while start_time.elapsed() < run_for {
                {
                    let state_view = state.view();
                    let transactions =
                        queue.collect_transactions_for_block(&state_view, max_txs_in_block);
                    drop(transactions);
                }
                height = height.checked_add(1).unwrap();

                let delay = Duration::from_millis((height.get() as u64 * 17) % 25);
                thread::sleep(delay);
                time_handle.advance(delay);
            }
        })
    };

    for handle in push_handles {
        handle.join().unwrap();
    }
    get_txs_handle.join().unwrap();

    // Validate the queue state.
    let array_queue: Vec<_> = core::iter::from_fn(|| queue.tx_hashes.pop()).collect();

    assert_eq!(array_queue.len(), queue.txs.len());
    for tx in array_queue {
        assert!(queue.txs.contains_key(&tx));
    }
    assert_eq!(queue.vacant_entry_warnings.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn queue_throttling() {
    let kura = Kura::blank_kura_for_testing();
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, bob_keypair) = gen_account_in("wonderland");
    let world = {
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
        let domain = Domain::new(domain_id.clone()).build(&alice_id);
        let alice_account = Account::new(alice_id.clone()).build(&alice_id);
        let bob_account = Account::new(bob_id.clone()).build(&bob_id);
        World::with([domain], [alice_account, bob_account], [])
    };
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);

    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(100),
            capacity: 100.try_into().unwrap(),
            capacity_per_user: 1.try_into().unwrap(),
            ..Config::default()
        },
        &time_source,
    );
    let queue = Arc::new(queue);

    // First push by Alice should be fine
    queue
        .push(
            accepted_tx_by(alice_id.clone(), &alice_keypair, &time_source),
            state.view(),
        )
        .expect("Failed to push tx into queue");

    // Second push by Alice excide limit and will be rejected
    let result = queue.push(
        accepted_tx_by(alice_id.clone(), &alice_keypair, &time_source),
        state.view(),
    );
    assert!(
        matches!(
            result,
            Err(Failure {
                tx: _,
                err: Error::MaximumTransactionsPerUser
            }),
        ),
        "Failed to match: {result:?}",
    );

    // First push by Bob should be fine despite previous Alice error
    queue
        .push(
            accepted_tx_by(bob_id.clone(), &bob_keypair, &time_source),
            state.view(),
        )
        .expect("Failed to push tx into queue");

    let transactions = queue.collect_transactions_for_block(&state.view(), nonzero!(10_usize));
    assert_eq!(transactions.len(), 2);
    let block_header = ValidBlock::new_dummy(&checked_random_queue_keypair().into_parts().1)
        .as_ref()
        .header();
    let mut state_block = state.block(block_header);
    // Put transaction hashes into state as if they were in the blockchain
    let transaction_hashes = transactions
        .into_iter()
        .map(|tx| tx.as_ref().hash())
        .collect();
    state_block
        .transactions
        .insert_block(transaction_hashes, nonzero!(1_usize));
    state_block.commit().unwrap();
    // Cleanup transactions
    let transactions = queue.collect_transactions_for_block(&state.view(), nonzero!(10_usize));
    assert!(transactions.is_empty());

    // After cleanup Alice and Bob pushes should work fine
    queue
        .push(
            accepted_tx_by(alice_id, &alice_keypair, &time_source),
            state.view(),
        )
        .expect("Failed to push tx into queue");

    queue
        .push(
            accepted_tx_by(bob_id, &bob_keypair, &time_source),
            state.view(),
        )
        .expect("Failed to push tx into queue");
}

// Lane-reservation tests are included here to retain their stable libtest paths.
include!("../lane_reservation_tests.rs");
// Restart and reconciliation tests share the same parent-module fixtures.
include!("../reservation_recovery_tests.rs");
