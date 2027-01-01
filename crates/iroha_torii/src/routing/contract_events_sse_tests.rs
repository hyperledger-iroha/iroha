//! Live contract-event delivery over real certified blocks.
use super::{
    super::account_history_sse::tests::{
        assert_ends_with_the_revocation, read_events, revocable_reader,
    },
    *,
};
use http_body_util::BodyExt as _;
use iroha_core::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

const READABLE: DataSpaceId = DataSpaceId::new(7);
const OTHER: DataSpaceId = DataSpaceId::new(8);

fn fixture() -> (SharedAppState, CertifiedTestChain) {
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::default(), 1))
        .expect("fixture genesis");
    let mut app = crate::mk_app_state_for_tests();
    let unique = Arc::get_mut(&mut app).expect("unshared app");
    unique.state = Arc::clone(chain.state());
    unique.kura = Arc::clone(chain.kura());
    (app, chain)
}

/// Commit one block, whose only transaction calls no contract, and return its height and hash.
fn commit_block(chain: &mut CertifiedTestChain) -> (u64, HashOf<BlockHeader>) {
    chain.commit(Vec::new());
    let height = chain.height();
    let hash = chain
        .state()
        .committed_block_hash_at_height(height)
        .expect("the block is committed");
    (height, hash)
}

fn event(name: &str, emitter: DataSpaceId) -> LiveContractEvent {
    LiveContractEvent {
        scope: ContractEmissionScope {
            emitter: Some(emitter),
            source: ContractEmissionSource::Public,
        },
        projection: ContractEventProjection {
            execution_hash_hex: String::new(),
            binding: None,
            record: Arc::new(ContractEventRecord {
                event_id: format!("{name}-{emitter}"),
                schema_version: 1,
                provenance: "emitted".to_owned(),
                authority: None,
                timestamp_ms: Some(1),
                output_index: 0,
                emission_index: 0,
                emission: Value::Null,
                block_height: 1,
                block_hash_hex: String::new(),
                result_ok: true,
                contract_address: String::new(),
                event_kind: name.to_owned(),
                participants: Vec::new(),
                asset_ids: Vec::new(),
                numeric_fields: Map::new(),
                payload: None,
                fee_payment: None,
            }),
        },
        json: format!("{{\"name\":\"{name}\",\"emitter\":\"{emitter}\"}}"),
    }
}

/// Let `app`'s streams find `events` at a committed block instead of reading it.
async fn publish(
    app: &SharedAppState,
    (height, hash): (u64, HashOf<BlockHeader>),
    events: Vec<LiveContractEvent>,
) {
    *app.live_contract_events.0.lock().await = Some((height, hash, events.into()));
}

fn open(app: &SharedAppState, kind: Option<&str>, maximum_backlog: u64) -> axum::body::Body {
    let visibility = DataspaceReadVisibility::new(BTreeSet::from([READABLE]), false);
    contract_events_stream(
        Arc::clone(app),
        ToriiDataspaceReadContext {
            app: Arc::clone(app),
            caller: None,
            admitted_visibility: visibility.clone(),
            fixed_visibility: Some(visibility),
        },
        contract_event_query_from_sse_params(&ContractEventsSseParams {
            event_kind: kind.map(str::to_owned),
            ..ContractEventsSseParams::default()
        }),
        maximum_backlog,
    )
    .into_response()
    .into_body()
}

#[tokio::test]
async fn a_live_stream_delivers_the_readable_and_requested_events_of_each_block() {
    let (app, mut chain) = fixture();
    let mut selective = open(&app, Some("Paid"), 64);
    let mut complete = open(&app, None, 64);
    let first = commit_block(&mut chain);
    publish(
        &app,
        first,
        vec![
            event("Paid", OTHER),
            event("Paid", READABLE),
            event("Closed", READABLE),
        ],
    )
    .await;
    assert_eq!(
        read_events(&mut selective, 1).await,
        [("contract_event".to_owned(), event("Paid", READABLE).json)]
    );
    assert_eq!(
        read_events(&mut complete, 2).await,
        ["Paid", "Closed"].map(|name| ("contract_event".to_owned(), event(name, READABLE).json))
    );
    // The second block is really read and holds no contract event. A stream has no request owner
    // then, so it must take its own; a refused read would end the stream before the third
    // block's event, which is the next one either stream sends.
    commit_block(&mut chain);
    let third = commit_block(&mut chain);
    publish(&app, third, vec![event("Paid", READABLE)]).await;
    for stream in [&mut selective, &mut complete] {
        assert_eq!(
            read_events(stream, 1).await,
            [("contract_event".to_owned(), event("Paid", READABLE).json)]
        );
    }
}

#[tokio::test]
async fn subscribers_share_one_read_and_a_late_one_does_not_displace_the_tip() {
    let (app, mut chain) = fixture();
    let (older, _) = commit_block(&mut chain);
    let (newer, hash) = commit_block(&mut chain);
    let live = &app.live_contract_events;
    let (first, second) = tokio::join!(live.at(&app, newer), live.at(&app, newer));
    let (first, second) = (first.expect("first read"), second.expect("second read"));
    assert!(Arc::ptr_eq(&first, &second));
    assert!(first.is_empty());
    live.at(&app, older).await.expect("older read");
    assert!(matches!(
        live.0.lock().await.as_ref(),
        Some((height, known, events)) if (*height, *known) == (newer, hash) && Arc::ptr_eq(events, &first)
    ));
    assert!(live.at(&app, newer + 1).await.is_err(), "not committed");
}

/// Poll `body` until its stream has the shared read of a block, which it has to wait for.
async fn poll_until_reading(app: &SharedAppState, body: &mut axum::body::Body) {
    let poll = async {
        while app.live_contract_events.0.try_lock().is_ok() {
            if let Ok(frame) = tokio::time::timeout(Duration::from_millis(5), body.frame()).await {
                let data = frame
                    .expect("the stream is still open")
                    .expect("frame")
                    .into_data()
                    .expect("data frame");
                assert!(data.starts_with(b":"), "only heartbeats: {data:?}");
            }
        }
    };
    tokio::time::timeout(crate::test_utils::HANG_LIMIT, poll)
        .await
        .expect("the stream reads the block");
}

/// The fixture on a node whose query memory is taken, and the permit that keeps it taken.
fn busy_fixture() -> (
    SharedAppState,
    CertifiedTestChain,
    tokio::sync::OwnedSemaphorePermit,
) {
    let (mut app, chain) = fixture();
    Arc::get_mut(&mut app)
        .expect("unshared app")
        .query_queue_timeout = Duration::ZERO;
    let pool = &app.query_fanout_inflight;
    let busy = pool
        .try_acquire_parts([pool.capacity_bytes()])
        .expect("free pool");
    (app, chain, busy)
}

/// A read that got no memory within one queue wait used to end its stream. A client that takes no
/// data stops the polling of its body, which used to keep the shared read from all others.
#[tokio::test]
async fn a_busy_node_delays_the_events_and_a_client_that_takes_no_data_delays_nobody() {
    let (app, mut chain, busy) = busy_fixture();
    let mut stalled = open(&app, None, 64);
    let mut live = open(&app, None, 64);
    commit_block(&mut chain);
    poll_until_reading(&app, &mut stalled).await;
    // Nobody polls the first body from here on.
    tokio::time::sleep(STREAM_READ_RETRY * 3).await;
    drop(busy);
    let next = commit_block(&mut chain);
    tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        publish(&app, next, vec![event("Paid", READABLE)]),
    )
    .await
    .expect("the shared read ends without its client");
    for stream in [&mut live, &mut stalled] {
        assert_eq!(
            read_events(stream, 1).await,
            [("contract_event".to_owned(), event("Paid", READABLE).json)]
        );
    }
}

/// The wait for memory must not outlive the authorization of the reader.
#[tokio::test]
async fn a_contract_event_stream_ends_when_its_grant_is_revoked_while_the_read_waits() {
    let (app, mut chain, _busy) = busy_fixture();
    let (context, revoke) = revocable_reader(0xDC);
    let mut body = contract_events_stream(
        Arc::clone(&app),
        context,
        contract_event_query_from_sse_params(&ContractEventsSseParams::default()),
        64,
    )
    .into_response()
    .into_body();
    commit_block(&mut chain);
    poll_until_reading(&app, &mut body).await;
    revoke();
    assert_ends_with_the_revocation(body).await;
    let guard = tokio::time::timeout(
        crate::test_utils::HANG_LIMIT,
        app.live_contract_events.0.lock(),
    )
    .await
    .expect("an ended stream leaves the shared read");
    drop(guard);
}

#[tokio::test]
async fn a_backlog_beyond_the_bound_ends_with_a_terminal_error() {
    let (app, mut chain) = fixture();
    let mut stream = open(&app, None, 1);
    commit_block(&mut chain);
    commit_block(&mut chain);
    let events = read_events(&mut stream, 1).await;
    assert_eq!(events[0].0, "stream_error");
    assert!(events[0].1.contains("\"stream_lagged\""), "{}", events[0].1);
    let terminal = tokio::time::timeout(crate::test_utils::HANG_LIMIT, stream.frame())
        .await
        .expect("a terminal stream ends");
    assert!(terminal.is_none());
}
