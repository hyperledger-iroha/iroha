// Event-driven forwarding: a fresh admission leaves before the next gossip tick, within the
// same per-peer suppression, target, frame and back-pressure rules, while resends stay
// paced by the periodic tick.

/// A closed gossiper whose relay back-pressure only the test itself can open: the relay
/// drop counters are process-wide and other tests may raise them concurrently.
fn fresh_test_gossiper() -> TransactionGossiper {
    let mut gossiper = closed_test_gossiper(NonZeroU32::new(2).unwrap());
    gossiper.last_drop_count = u64::MAX;
    gossiper.last_drop_at = None;
    gossiper
}

/// Admit one signed fixture through the ordinary queue path and return its identity.
/// Every fresh position is sampled once to read the incarnation, then restored in order.
fn admit_fresh(gossiper: &TransactionGossiper, message: &str) -> (EntrypointHash, u64) {
    let (_signed, accepted) = build_transaction(message);
    let hash = accepted.hash_as_entrypoint();
    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("queue admits the fixture");
    let fresh = gossiper
        .queue
        .fresh_gossip_batch(u32::MAX, &gossiper.state.view());
    gossiper
        .queue
        .requeue_fresh_gossip_admissions(fresh.iter().map(|entry| entry.incarnation).collect());
    let incarnation = fresh
        .iter()
        .find(|entry| entry.hash == hash)
        .expect("the admission waits in the fresh list")
        .incarnation;
    (hash, incarnation)
}

#[test]
fn queue_admission_joins_the_fresh_gossip_list() {
    let gossiper = fresh_test_gossiper();
    let (_signed, accepted) = build_transaction("fresh list");
    let hash = accepted.hash_as_entrypoint();
    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("queue admits the fixture");
    assert_eq!(
        gossiper.queue.fresh_gossip_len(),
        1,
        "a new admission waits for its first forward in the fresh list"
    );
    let view = gossiper.state.view();
    let fresh = gossiper.queue.fresh_gossip_batch(1, &view);
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].hash, hash);
    // Once offered, the same admission returns only as a due resend.
    gossiper
        .queue
        .requeue_gossip_admissions(vec![fresh[0].incarnation]);
    assert_eq!(gossiper.queue.fresh_gossip_len(), 0);
    assert!(gossiper.queue.fresh_gossip_batch(1, &view).is_empty());
    assert_eq!(gossiper.queue.gossip_batch(1, &view)[0].hash, hash);
}

#[tokio::test(flavor = "current_thread")]
async fn queue_admission_wakes_the_gossiper() {
    let gossiper = fresh_test_gossiper();
    let wake = gossiper.queue.fresh_gossip_wake();
    admit_fresh(&gossiper, "admission wake");
    // The stored permit completes the gossiper's next wait without a timer.
    let woke = tokio::time::timeout(crate::unit_test_support::HANG_LIMIT, wake.notified())
        .await
        .is_ok();
    assert!(woke, "an admission must wake the gossiper");
}

#[test]
fn forward_pass_offers_fresh_admissions_before_the_next_tick() {
    let mut gossiper = fresh_test_gossiper();
    let (_, incarnation) = admit_fresh(&gossiper, "forward before tick");
    let tick = gossiper.gossip_tick;
    assert_eq!(
        gossiper.forward_fresh_gossip(),
        worker::FreshBacklog::Idle,
        "one admission fits one forward pass"
    );
    assert_eq!(gossiper.gossip_tick, tick, "a forward pass is not a tick");
    assert_eq!(gossiper.queue.fresh_gossip_len(), 0);
    assert!(!gossiper.queue.has_gossip_candidates());
    assert_eq!(gossiper.forwarded, vec![incarnation]);
    // The periodic tick still offers fresh admissions a forward pass has not reached.
    let (_, later) = admit_fresh(&gossiper, "tick still serves fresh work");
    gossiper.gossip_transactions();
    assert_eq!(gossiper.queue.fresh_gossip_len(), 0);
    assert!(gossiper.forwarded.is_empty());
    let slot = usize::try_from(tick % 2).unwrap();
    let mut deferred = gossiper.gossip_deferred[slot].clone();
    deferred.sort_unstable();
    assert_eq!(deferred, vec![incarnation, later]);
}

#[test]
fn forwarded_admission_waits_a_full_resend_horizon() {
    let mut gossiper = fresh_test_gossiper();
    let (hash, _) = admit_fresh(&gossiper, "forwarded resend horizon");
    gossiper.forward_fresh_gossip();
    assert!(!gossiper.queue.has_gossip_candidates());
    for _ in 0..2 {
        gossiper.begin_gossip_tick();
        assert!(
            !gossiper.queue.has_gossip_candidates(),
            "a forwarded admission waits a full resend horizon before its first resend"
        );
        gossiper.advance_gossip_tick();
    }
    gossiper.begin_gossip_tick();
    let resend = gossiper.queue.gossip_batch(1, &gossiper.state.view());
    assert_eq!(resend.len(), 1);
    assert_eq!(resend[0].hash, hash);
}

#[test]
fn forward_pass_holds_fresh_admissions_under_relay_backpressure() {
    let mut gossiper = fresh_test_gossiper();
    // A cooldown far longer than this test, opened by a drop no later counter exceeds.
    gossiper.gossip_period = Duration::from_secs(60);
    gossiper.last_drop_at = Some(Instant::now());
    admit_fresh(&gossiper, "backpressure");
    assert_eq!(gossiper.forward_fresh_gossip(), worker::FreshBacklog::Idle);
    assert_eq!(
        gossiper.queue.fresh_gossip_len(),
        1,
        "relay back-pressure holds fresh admissions for the periodic tick"
    );
    assert!(gossiper.forwarded.is_empty());
    // Later events do not re-arm a forward the cooldown would refuse.
    assert_eq!(
        worker::Handler::fresh_backlog(&gossiper),
        worker::FreshBacklog::Idle
    );
    gossiper.last_drop_at = None;
    assert_eq!(
        worker::Handler::fresh_backlog(&gossiper),
        worker::FreshBacklog::Linger
    );
}

#[test]
fn forward_pass_leaves_due_resends_to_the_tick() {
    let mut gossiper = fresh_test_gossiper();
    // One frame carries both admissions, so only the sampling rule decides what a pass offers:
    // an entry the frame cannot carry would be refilled into the fresh list instead.
    gossiper.tx_frame_cap = 1 << 20;
    let (due, _) = admit_fresh(&gossiper, "due resend");
    let sampled = gossiper.queue.gossip_batch_with_state(1, &gossiper.state);
    assert_eq!(sampled[0].hash, due);
    gossiper.queue.requeue_gossip_hashes([due]);
    let (_, fresh) = admit_fresh(&gossiper, "fresh beside a due resend");
    gossiper.forward_fresh_gossip();
    assert_eq!(
        gossiper.forwarded,
        vec![fresh],
        "a forward pass leaves due resends to the periodic tick"
    );
    assert_eq!(gossiper.queue.fresh_gossip_len(), 0);
    let view = gossiper.state.view();
    let tick_batch = gossiper.queue.gossip_batch(2, &view);
    assert_eq!(tick_batch.len(), 1);
    assert_eq!(tick_batch[0].hash, due);
}

#[test]
fn full_fresh_batches_cannot_starve_due_resends() {
    let mut gossiper = fresh_test_gossiper();
    gossiper.gossip_size = NonZeroU32::MIN;
    gossiper.tx_frame_cap = 1 << 20;
    let (_, due) = admit_fresh(&gossiper, "due head");
    let (_, next_due) = admit_fresh(&gossiper, "due tail");
    let sampled = gossiper.queue.gossip_batch_with_state(2, &gossiper.state);
    assert_eq!(sampled.len(), 2);
    gossiper
        .queue
        .requeue_gossip_admissions(vec![due, next_due]);

    let (_, fresh) = admit_fresh(&gossiper, "fresh head");
    gossiper.gossip_transactions();
    let (_, next_fresh) = admit_fresh(&gossiper, "fresh tail");
    gossiper.gossip_transactions();

    // Each tick used its single slot and advanced exactly one list head.
    assert_eq!(gossiper.gossip_deferred[0], [fresh]);
    assert_eq!(
        gossiper.gossip_deferred[1],
        [due],
        "a due resend must advance despite continuous fresh admissions"
    );
    let waiting = gossiper.queue.gossip_batch_with_state(2, &gossiper.state);
    assert_eq!(
        waiting
            .iter()
            .map(|entry| entry.incarnation)
            .collect::<Vec<_>>(),
        [next_fresh, next_due]
    );
}

#[test]
fn forward_pass_refills_entries_its_frame_could_not_carry() {
    let mut gossiper = fresh_test_gossiper();
    let (first, _) = admit_fresh(&gossiper, "frame one");
    let (second, _) = admit_fresh(&gossiper, "frame two");
    // Size the frame for exactly one of the two sampled admissions.
    let view = gossiper.state.view();
    let sampled = gossiper.queue.fresh_gossip_batch(2, &view);
    drop(view);
    assert_eq!(sampled.len(), 2);
    let one = partition_gossip_batch(1, usize::MAX, GossipPlane::Public, sampled.clone());
    assert_eq!(one.message.txs.len(), 1);
    let both = partition_gossip_batch(2, usize::MAX, GossipPlane::Public, sampled.clone());
    assert!(one.encoded_len < both.encoded_len);
    gossiper.tx_frame_cap = both.encoded_len - 1;
    gossiper
        .queue
        .requeue_fresh_gossip_admissions(sampled.iter().map(|entry| entry.incarnation).collect());
    assert_eq!(gossiper.queue.fresh_gossip_len(), 2);
    assert_eq!(
        gossiper.forward_fresh_gossip(),
        worker::FreshBacklog::Ready,
        "the entry a full frame left behind leaves at once"
    );
    assert_eq!(gossiper.queue.fresh_gossip_len(), 1);
    assert_eq!(gossiper.forwarded.len(), 1);
    assert_eq!(gossiper.forward_fresh_gossip(), worker::FreshBacklog::Idle);
    assert_eq!(gossiper.queue.fresh_gossip_len(), 0);
    let mut offered = gossiper
        .forwarded
        .iter()
        .map(|incarnation| {
            sampled
                .iter()
                .find(|entry| entry.incarnation == *incarnation)
                .expect("offered sample")
                .hash
        })
        .collect::<Vec<_>>();
    offered.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(offered, expected);
}

#[test]
fn fresh_backlog_lingers_below_one_wire_batch_and_is_ready_at_one() {
    let mut gossiper = fresh_test_gossiper();
    gossiper.gossip_size = NonZeroU32::new(2).unwrap();
    assert_eq!(
        gossiper.classify_fresh_backlog(false),
        worker::FreshBacklog::Idle
    );
    admit_fresh(&gossiper, "linger one");
    assert_eq!(
        gossiper.classify_fresh_backlog(false),
        worker::FreshBacklog::Linger
    );
    assert_eq!(
        gossiper.classify_fresh_backlog(true),
        worker::FreshBacklog::Ready,
        "a pass that left entries behind forwards them at once"
    );
    admit_fresh(&gossiper, "linger two");
    assert_eq!(
        gossiper.classify_fresh_backlog(false),
        worker::FreshBacklog::Ready
    );
}
