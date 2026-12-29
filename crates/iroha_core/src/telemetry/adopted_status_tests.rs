// Status over a journal adopted from the original Taira network: the predecessor release wrote
// blocks 1 to A, so this release can read a block body only from A+1 on.
use crate::{
    kura::taira_fixture::{ArchiveFixture, Startup},
    state::native_execution_tip::taira_fixture::{AdoptedTairaStore, Adoption},
    sumeragi::certified_chain::taira_suffix_fixture::SuffixAuthor,
};
use iroha_torii_shared::status::{BuildStatus, Status};

/// Last archived height of the fixture.
const A: u64 = 3;

/// Telemetry over the journal and the State of one adopted store.
struct AdoptedStatus {
    store: AdoptedTairaStore,
    telemetry: Telemetry,
    _child: Child,
    clock: MockTimeHandle,
}

impl AdoptedStatus {
    fn start(store: AdoptedTairaStore) -> Self {
        let local = checked_peer_id();
        let mut peers = store.state().world.peers.block();
        peers.get_mut().extend([local.clone()]);
        peers.commit();
        let (_, online_peers) = watch::channel(OnlinePeers::default());
        let (clock, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(
            iroha_config::parameters::actual::Queue::default(),
            &time_source,
        ));
        let (telemetry, child) = start(
            Arc::new(Metrics::default()),
            Arc::clone(store.state()),
            Arc::clone(store.kura()),
            queue,
            (online_peers, local),
            time_source,
            true,
        )
        .expect("test telemetry resource registration");
        Self {
            store,
            telemetry,
            _child: child,
            clock,
        }
    }

    async fn status(&self) -> Result<(Status, u64), StatusSnapshotError> {
        self.telemetry
            .status_snapshot(&BuildStatus::default())
            .await
            .map(OwnedStatus::into_parts)
    }

    /// Height and hash of the last block that the walk classified.
    async fn latest(&self) -> Option<(u64, HashOf<BlockHeader>)> {
        let report = *self.telemetry.last_reported_block.read().await;
        report.map(|report| (report.height as u64, report.hash))
    }

    /// Let State commit a block that the journal already stores.
    fn apply(&self, height: u64) {
        let mut journal = self.store.state().block_hashes.block();
        journal.push_for_tests(self.store.hash(height));
        journal.commit_for_tests();
    }

    /// Take the last block back from State. The journal keeps it.
    fn revert(&self) {
        let journal = self.store.state().block_hashes.block_and_revert();
        journal.commit_for_tests();
    }

    /// Ask for the status and hold the walk after its first chunk, which ends at `height`.
    async fn pause_after_first_chunk(
        &self,
        height: u64,
    ) -> (
        oneshot::Sender<()>,
        oneshot::Receiver<Result<OwnedStatus, StatusSnapshotError>>,
    ) {
        let (entered, ready) = oneshot::channel();
        let (resume, wait) = oneshot::channel();
        let (reply, response) = oneshot::channel();
        for message in [
            Message::TestChunkBarrier {
                entered,
                resume: wait,
            },
            Message::Status {
                build: BuildStatus::default(),
                deadline: tokio::time::Instant::now() + METRICS_SYNC_TIMEOUT,
                reply,
            },
        ] {
            self.telemetry
                .actor
                .send(message)
                .await
                .unwrap_or_else(|_| panic!("live status owner"));
        }
        // The clock is paused, so a walk that ends without a chunk fails here at once.
        let end = tokio::time::timeout(Duration::from_secs(60), ready)
            .await
            .expect("the walk finishes its first chunk")
            .unwrap();
        assert_eq!(end as u64, height);
        (resume, response)
    }

    /// The same store under a new process: every counter of the old one is gone.
    fn restart(self) -> Self {
        let Self { store, .. } = self;
        Self::start(store)
    }
}

/// Every height whose block the status asked Kura for, in order.
async fn reads(telemetry: &Telemetry) -> Vec<usize> {
    let (reply, reads) = oneshot::channel();
    telemetry
        .actor
        .send(Message::TestInspectStatusReads { reply })
        .await
        .unwrap_or_else(|_| panic!("live status owner"));
    reads.await.expect("the actor reports its reads")
}

/// The counters that add up blocks: accepted, rejected and all transactions, blocks that are not
/// empty, and inputs of the global lane.
fn sums(telemetry: &Telemetry) -> [u64; 5] {
    let metrics = &telemetry.metrics;
    let transactions = |label: &str| metrics.txs.with_label_values(&[label]).get();
    [
        transactions("accepted"),
        transactions("rejected"),
        transactions("total"),
        metrics.block_height_non_empty.get(),
        metrics
            .sumeragi_global_work_inputs_total
            .with_label_values(&["0"])
            .get(),
    ]
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn an_adopted_network_reports_its_true_height_and_counts_from_the_cut() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(2, 2));
    let tip_time = sut.store.block(A + 2).header().creation_time();
    let genesis_time = sut.store.archive.proof(1).block_header.creation_time();
    let now = tip_time + Duration::from_millis(1_500);
    sut.clock.set(now);

    let (status, height) = sut.status().await.expect("status of an adopted store");
    // Present state: the true values.
    assert_eq!((status.blocks, height), (A + 2, A + 2));
    assert_eq!(sut.latest().await, Some((A + 2, sut.store.hash(A + 2))));
    assert_eq!(status.commit_time_ms, 1_500);
    assert_eq!(status.uptime.0, now.checked_sub(genesis_time).unwrap());
    // Sums: only A+1 and A+2, with one accepted transaction each.
    assert_eq!((status.txs_approved, status.txs_rejected), (2, 0));
    assert_eq!(status.blocks_non_empty, 2);
    assert_eq!(sums(&sut.telemetry), [2, 0, 2, 2, 2]);
    // No height at or below A was asked for, neither by the walk nor for the genesis time.
    assert_eq!(reads(&sut.telemetry).await, [4, 5]);

    // The same registry stands behind `/metrics`.
    let metrics = sut.telemetry.metrics_fresh_checked().await.unwrap();
    let text = metrics.try_to_string().unwrap();
    for line in ["block_height 5", "block_height_non_empty 2"] {
        assert!(text.lines().any(|found| found == line), "missing {line}");
    }
    assert_eq!(reads(&sut.telemetry).await, [4, 5]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_later_sync_continues_after_the_last_classified_current_block() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(3, 2));
    assert_eq!(sut.status().await.unwrap().1, A + 2);
    assert_eq!(sums(&sut.telemetry), [2, 0, 2, 2, 2]);

    sut.apply(A + 3);
    let (status, height) = sut.status().await.unwrap();
    assert_eq!((status.blocks, height), (A + 3, A + 3));
    assert_eq!(sut.latest().await, Some((A + 3, sut.store.hash(A + 3))));
    assert_eq!(sums(&sut.telemetry), [3, 0, 3, 3, 3]);
    assert_eq!(reads(&sut.telemetry).await, [4, 5, 6]);

    // Without a new block nothing is read or counted again.
    assert_eq!(sut.status().await.unwrap().1, A + 3);
    assert_eq!(sums(&sut.telemetry), [3, 0, 3, 3, 3]);
    assert_eq!(reads(&sut.telemetry).await, [4, 5, 6]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_state_that_grows_over_the_cut_counts_from_the_first_current_block() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(2, 1));
    // State below A: there is no true status yet. Nothing is kept from the refused request.
    sut.revert();
    sut.revert();
    assert_eq!(sut.store.state().committed_height() as u64, A - 1);
    assert!(matches!(
        sut.status().await,
        Err(StatusSnapshotError::StateUnavailable)
    ));
    assert_eq!(sut.telemetry.metrics.block_height.get(), 0);

    // State at A: the archive holds every block, so the height is true and all sums are zero.
    sut.apply(A);
    let (status, height) = sut.status().await.unwrap();
    assert_eq!((status.blocks, height), (A, A));
    assert_eq!(status.commit_time_ms, 0);
    assert_eq!(sums(&sut.telemetry), [0; 5]);
    assert_eq!(sut.latest().await, None);
    assert_eq!(reads(&sut.telemetry).await, Vec::<usize>::new());

    for (height, expected) in [(A + 1, vec![4]), (A + 2, vec![4, 5])] {
        sut.apply(height);
        let (status, classified) = sut.status().await.unwrap();
        assert_eq!((status.blocks, classified), (height, height));
        let current = height - A;
        assert_eq!(
            sums(&sut.telemetry),
            [current, 0, current, current, current]
        );
        assert_eq!(sut.latest().await, Some((height, sut.store.hash(height))));
        assert_eq!(reads(&sut.telemetry).await, expected);
    }
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_restart_between_two_chunks_counts_every_current_block_once() {
    // A chunk holds 64 blocks, so the walk ends its first chunk at A+64 and needs a second.
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(65, 65));
    let first = sut.pause_after_first_chunk(A + 64).await;
    assert_eq!(sut.telemetry.metrics.block_height.get(), A + 64);
    assert_eq!(sums(&sut.telemetry), [64, 0, 64, 64, 64]);
    drop(first);

    // The new process begins again after the cut, not at block 1 and not at A+65.
    let sut = sut.restart();
    let (resume, response) = sut.pause_after_first_chunk(A + 64).await;
    assert_eq!(sut.telemetry.metrics.block_height.get(), A + 64);
    assert_eq!(sums(&sut.telemetry), [64, 0, 64, 64, 64]);
    // The request expires between the chunks. The walk still finishes its fixed target.
    tokio::time::advance(METRICS_SYNC_TIMEOUT).await;
    resume.send(()).unwrap();
    assert!(matches!(
        response.await.unwrap(),
        Err(StatusSnapshotError::DeadlineElapsed)
    ));
    let (status, height) = sut.status().await.unwrap();
    assert_eq!((status.blocks, height), (A + 65, A + 65));
    assert_eq!(sums(&sut.telemetry), [65, 0, 65, 65, 65]);
    assert_eq!(
        reads(&sut.telemetry).await,
        (4..=68).collect::<Vec<usize>>()
    );
}

#[tokio::test(start_paused = true)]
async fn an_ordinary_network_still_reads_and_counts_every_block_from_genesis() {
    let sut = SystemUnderTest::new_native();
    for _ in 0..2 {
        sut.mock_time_handle.advance(Duration::from_millis(1));
        sut.commit_block(sut.create_block());
    }
    assert_eq!(sut.kura.first_readable_height(), NonZeroUsize::MIN);
    let blocks = (1..=3)
        .map(|height| {
            sut.kura
                .get_block(
                    NonZeroUsize::new(height).unwrap(),
                    &sut.state.ivm_execution_budget(),
                )
                .expect("funded history read")
                .expect("committed block")
        })
        .collect::<Vec<_>>();
    let transactions = blocks
        .iter()
        .map(|block| block.external_transactions().len() as u64)
        .sum::<u64>();
    let genesis_time = blocks[0].header().creation_time();
    sut.mock_time_handle
        .set(genesis_time + Duration::from_millis(1_500));

    let (status, height) = sut
        .telemetry
        .status_snapshot(&BuildStatus::default())
        .await
        .expect("status of an ordinary network")
        .into_parts();
    assert_eq!((status.blocks, height), (3, 3));
    assert_eq!(status.blocks_non_empty, 3);
    assert_eq!(status.txs_approved + status.txs_rejected, transactions);
    assert_eq!(status.uptime.0, Duration::from_millis(1_500));
    // Classification keeps the genesis timestamp without reading the body twice.
    assert_eq!(reads(&sut.telemetry).await, [1, 2, 3]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_missing_first_current_block_is_reported_and_adds_nothing() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(2, 2));
    let first = NonZeroUsize::new(4).unwrap();
    sut.store
        .kura()
        .corrupt_canonical_body_for_testing(first)
        .expect("remove the body of A+1");
    for _ in 0..2 {
        // The error of a missing block on every network, and again on the next request.
        assert!(matches!(
            sut.status().await,
            Err(StatusSnapshotError::MissingBlock)
        ));
        assert_eq!(sums(&sut.telemetry), [0; 5]);
        assert_eq!(sut.latest().await, None);
        // The signed boundary proves A. Nothing after it was classified.
        assert_eq!(sut.telemetry.metrics.block_height.get(), A);
    }
    assert_eq!(reads(&sut.telemetry).await, [4, 4]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_missing_later_current_block_adds_nothing_from_its_chunk() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::new(3, 3));
    sut.store
        .kura()
        .corrupt_canonical_body_for_testing(NonZeroUsize::new(5).unwrap())
        .expect("remove the body of A+2");
    for _ in 0..2 {
        assert!(matches!(
            sut.status().await,
            Err(StatusSnapshotError::MissingBlock)
        ));
        // A+1 was read, but no part of an unfinished chunk is published.
        assert_eq!(sums(&sut.telemetry), [0; 5]);
        assert_eq!(sut.latest().await, None);
        assert_eq!(sut.telemetry.metrics.block_height.get(), A);
    }
    assert_eq!(reads(&sut.telemetry).await, [4, 5, 4, 5]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn an_archive_without_its_checkpoint_keeps_the_refusal_of_kura() {
    let sut = AdoptedStatus::start(AdoptedTairaStore::with(Adoption {
        stored: 2,
        committed: 2,
        startup: Startup::Uninstalled,
        anchored: true,
    }));
    let error = sut.status().await.unwrap_err();
    assert!(
        matches!(&error, StatusSnapshotError::HistoryRead(text)
            if text.contains("Taira predecessor bodies require the authenticated archive reader")),
        "{error:?}"
    );
    assert_eq!(sut.telemetry.metrics.block_height.get(), 0);
    assert_eq!(sums(&sut.telemetry), [0; 5]);
    assert_eq!(reads(&sut.telemetry).await, [1]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
async fn a_state_that_differs_from_the_signed_boundary_at_a_is_refused() {
    let archive = ArchiveFixture::new();
    let blocks = SuffixAuthor::after(
        archive.anchor(),
        crate::sumeragi::test_chain::fixture_keys(),
        1_000,
    )
    .extend(2);
    let mut pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
    pins.archived_block = HashOf::from_untyped_unchecked(Hash::new(b"another block at A"));
    let sut = AdoptedStatus::start(AdoptedTairaStore::assemble(
        archive,
        pins,
        blocks,
        Adoption {
            stored: 2,
            committed: 2,
            // The startup audit would refuse these pins before any status exists.
            startup: Startup::Unaudited,
            anchored: true,
        },
    ));
    assert!(matches!(
        sut.status().await,
        Err(StatusSnapshotError::JournalMismatch)
    ));
    assert_eq!(sut.telemetry.metrics.block_height.get(), 0);
    assert_eq!(sums(&sut.telemetry), [0; 5]);
    assert_eq!(reads(&sut.telemetry).await, Vec::<usize>::new());
}

#[tokio::test(start_paused = true)]
async fn portable_status_uses_certified_cut_and_requires_every_suffix_body() {
    let fixture = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(crate::snapshot::tests::transferred_checkpoint_fixture)
        .unwrap()
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
    let state = &fixture.restored;
    let local = checked_peer_id();
    let mut peers = state.world.peers.block();
    peers.get_mut().extend([local.clone()]);
    peers.commit();
    let (_, online) = watch::channel(OnlinePeers::default());
    let elapsed = Duration::from_secs(10);
    let genesis = fixture.source.committed(1).block().header().creation_time();
    let (_clock, time) = TimeSource::new_mock(genesis + elapsed);
    let queue = Arc::new(Queue::test(
        iroha_config::parameters::actual::Queue::default(),
        &time,
    ));
    let (telemetry, _child) = start(
        Arc::new(Metrics::default()),
        Arc::clone(state),
        Arc::clone(&fixture.kura),
        queue,
        (online, local),
        time,
        true,
    )
    .unwrap();
    let build = BuildStatus::default();
    let (status, height) = telemetry
        .status_snapshot(&build)
        .await
        .unwrap()
        .into_parts();
    assert_eq!((status.blocks, height, status.uptime.0), (2, 2, elapsed));
    assert_eq!(sums(&telemetry), [0; 5]);
    // Mimic publication of the certified successor in the applied journal.
    let mut journal = state.block_hashes.block();
    journal.push_for_tests(fixture.source.committed(3).block_hash());
    journal.commit_for_tests();
    fixture
        .kura
        .corrupt_canonical_body_for_testing(NonZeroUsize::new(3).unwrap())
        .unwrap();
    assert!(matches!(
        telemetry.status_snapshot(&build).await,
        Err(StatusSnapshotError::MissingBlock)
    ));
    assert_eq!(telemetry.metrics.block_height.get(), 2);
    assert_eq!(sums(&telemetry), [0; 5]);
    assert_eq!(reads(&telemetry).await, [1, 3]);
}
