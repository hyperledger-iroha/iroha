use iroha_core::{
    runtime::{activate_additions_for_testing, keyed_state},
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

use super::*;

fn chain(edit: impl FnOnce(&mut World)) -> CertifiedTestChain {
    let mut world = World::new();
    keyed_state::install_for_test(&mut world);
    edit(&mut world);
    CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap()
}

/// Commit up to `height`, one follow after every block.
fn grow(window: &RecentStateRows, chain: &mut CertifiedTestChain, height: u64, now: Instant) {
    while chain.height() < height {
        chain.commit(Vec::new());
        drop(window.follow(chain.state(), now));
    }
}

#[test]
fn the_window_keeps_consecutive_heights_up_to_its_count() {
    let mut chain = chain(|_| {});
    let window = RecentStateRows::default();
    let now = Instant::now();
    // Nobody can verify genesis, so there is nothing to keep.
    assert!(window.follow(chain.state(), now).is_empty());
    assert_eq!(window.heights(), None);

    grow(&window, &mut chain, 4, now);
    assert_eq!(window.heights(), Some((2, 4)));
    for height in 2..=4 {
        let kept = window.at(height).unwrap();
        assert_eq!(kept.tip().height(), height);
        assert_eq!(
            kept.tip().iroha_hash(),
            chain.committed(height).block_hash()
        );
    }
    assert!(window.at(1).is_none() && window.at(5).is_none());
    // Looking again changes nothing.
    assert!(window.follow(chain.state(), now).is_empty());
    assert_eq!(window.heights(), Some((2, 4)));

    // The State still has a height that the worker missed, but not two.
    chain.commit(Vec::new());
    chain.commit(Vec::new());
    assert!(window.follow(chain.state(), now).is_empty());
    assert_eq!(window.heights(), Some((2, 6)));
    for _ in 0..3 {
        chain.commit(Vec::new());
    }
    assert_eq!(window.follow(chain.state(), now).len(), 5);
    assert_eq!(window.heights(), Some((9, 9)));

    let last = 9 + EARLIER_HEIGHTS as u64;
    grow(&window, &mut chain, last, now);
    assert_eq!(window.heights(), Some((9, last)));
    grow(&window, &mut chain, last + 1, now);
    assert_eq!(window.heights(), Some((10, last + 1)));
}

#[test]
fn replaced_rows_go_by_age_and_as_soon_as_execution_needs_their_memory() {
    let mut chain = chain(|_| {});
    let window = RecentStateRows::default();
    let pool = chain.state().ivm_execution_budget();
    let start = Instant::now();
    grow(&window, &mut chain, 6, start);
    let holding = pool.reserved_bytes();

    // The age counts from the next block on, and the present height never ages.
    let expiry = start + EARLIER_AGE;
    let early = expiry - Duration::from_millis(1);
    assert!(window.follow(chain.state(), early).is_empty());
    assert_eq!(window.heights(), Some((2, 6)));
    let dropped = window.follow(chain.state(), expiry);
    assert_eq!(dropped.len(), 4);
    assert_eq!(window.heights(), Some((6, 6)));
    assert_eq!(pool.reserved_bytes(), holding);
    drop(dropped);
    assert!(pool.reserved_bytes() < holding, "the old rows are returned");
    assert!(!window.holds_earlier());

    // More than half of the pool in use: keep only what the State holds anyway.
    grow(&window, &mut chain, 9, start);
    assert_eq!(window.heights(), Some((6, 9)));
    let used = pool.reserved_bytes();
    pool.set_limit_bytes(2 * used);
    assert!(window.follow(chain.state(), start).is_empty());
    pool.set_limit_bytes(2 * used - 2);
    assert_eq!(window.follow(chain.state(), start).len(), 3);
    assert_eq!(window.heights(), Some((9, 9)));
}

#[test]
fn another_schema_starts_the_window_again() {
    let mut first = chain(|_| {});
    let mut same = chain(|_| {});
    let mut other = chain(|world| {
        activate_additions_for_testing(world, "iroha.kaigi.sessions.v1").unwrap();
    });
    let now = Instant::now();
    first.commit(Vec::new());
    for chain in [&mut same, &mut other] {
        chain.commit(Vec::new());
        chain.commit(Vec::new());
    }
    for (next, heights) in [(&same, (2, 3)), (&other, (3, 3))] {
        let window = RecentStateRows::default();
        drop(window.follow(first.state(), now));
        drop(window.follow(next.state(), now));
        assert_eq!(window.heights(), Some(heights));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_follows_every_publication_and_stops_on_shutdown() {
    let mut chain = chain(|_| {});
    let window = Arc::new(RecentStateRows::default());
    let shutdown = ShutdownSignal::new();
    let worker = tokio::spawn(keep(
        window.clone(),
        chain.state().clone(),
        shutdown.clone(),
    ));
    for height in 2..=5 {
        chain.commit(Vec::new());
        tokio::time::timeout(Duration::from_secs(30), async {
            while window.heights() != Some((2, height)) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the worker follows without being asked");
    }
    // No block follows, and memory pressure alone still ends the earlier heights.
    let pool = chain.state().ivm_execution_budget();
    pool.set_limit_bytes(pool.reserved_bytes());
    tokio::time::timeout(Duration::from_secs(30), async {
        while window.heights() != Some((5, 5)) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the worker returns the memory without a commit");
    shutdown.send();
    assert_eq!(
        worker.await.unwrap(),
        ToriiCriticalWorkerExit::StoppedByShutdown
    );
}
