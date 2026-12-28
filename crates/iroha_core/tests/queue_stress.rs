//! Exercise public queue admission and guard release alongside the mock-clock expiry unit test.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

use std::{borrow::Cow, num::NonZeroUsize, sync::Arc, time::Duration};

use iroha_config::parameters::actual::Queue as QueueConfig;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::{Error, Queue},
    state::{State, World},
    tx::AcceptedTransaction,
};
use iroha_crypto::KeyPair;
use iroha_data_model::{domain::Domain, prelude::*};
use iroha_primitives::time::TimeSource;
use nonzero_ext::nonzero;

fn build_state() -> (State, ChainId, AccountId, KeyPair) {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();

    let key_pair = KeyPair::random();
    let (public_key, _) = key_pair.clone().into_parts();
    let domain_id: DomainId =
        DomainId::try_new("queue-stress", "universal").expect("static domain id");
    let account_id = AccountId::of(public_key);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty());

    let mut state = State::new_for_testing(world, kura, query_handle);
    let chain_id = ChainId::from("queue-stress-chain");
    state.chain_id = chain_id.clone();

    (state, chain_id, account_id, key_pair)
}

fn queue_config(capacity: usize, ttl: Duration) -> QueueConfig {
    QueueConfig {
        capacity: NonZeroUsize::new(capacity).expect("non-zero capacity"),
        capacity_per_user: NonZeroUsize::new(capacity).expect("non-zero per-user capacity"),
        transaction_time_to_live: ttl,
        ..QueueConfig::default()
    }
}

fn make_transaction(
    chain_id: &ChainId,
    authority: &AccountId,
    key_pair: &KeyPair,
    nonce: usize,
    time_source: &TimeSource,
) -> AcceptedTransaction<'static> {
    let mut builder =
        TransactionBuilder::new_with_time_source(chain_id.clone(), authority.clone(), time_source)
            .with_instructions([Log::new(Level::INFO, format!("noop-{nonce}"))]);
    builder.set_ttl(Duration::from_secs(60));
    let tx = builder.sign(key_pair.private_key());
    AcceptedTransaction::new_unchecked(Cow::Owned(tx))
}

#[test]
fn expired_admissions_do_not_block_fresh_transactions() {
    let (state, chain_id, authority, key_pair) = build_state();
    let (events_sender, _events_receiver) = tokio::sync::broadcast::channel(8);
    let queue = Arc::new(Queue::from_config(
        queue_config(4, Duration::from_secs(60)),
        events_sender,
    ));

    // Stale signatures must not consume capacity. Only the queue unit test
    // advances time between admission and selection, using a shared mock clock.
    let (_, stale) = TimeSource::new_mock(Duration::from_secs(1));
    let live = TimeSource::new_system();
    for i in 0..32 {
        let expired = make_transaction(&chain_id, &authority, &key_pair, i, &stale);
        let failure = queue
            .push(expired, state.view())
            .expect_err("reject stale transaction");
        assert!(matches!(failure.err, Error::Expired));
        assert_eq!(queue.queued_len(), 0);

        let fresh = make_transaction(&chain_id, &authority, &key_pair, i, &live);
        let hash = fresh.hash();
        queue
            .push(fresh, state.view())
            .expect("admit fresh transaction");
        let mut guards = Vec::new();
        queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);
        assert_eq!(guards.len(), 1);
        assert_eq!(guards[0].as_accepted().hash(), hash);
        drop(guards);
        assert_eq!(queue.queued_len(), 0);
        assert_eq!(queue.active_len(), 0);
    }
}
