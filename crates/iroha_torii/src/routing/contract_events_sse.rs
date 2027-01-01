//! `GET /v1/contracts/events/sse`: live contract events.
//!
//! The stream follows the canonical successors of the committed State visible at admission. All
//! subscribers deliver the events of the same blocks, so each block is read, authenticated and
//! encoded once: the first subscriber to need it does the work under one query-memory owner on a
//! blocking thread, and the others share the result. What a subscriber may see is decided for
//! every frame from its current data space visibility.
use super::*;
use crate::{SharedAppState, history_producer::HistoryProducerOwner};

/// One contract event with the committed source that decides who may read it.
struct LiveContractEvent {
    scope: ContractEmissionScope,
    projection: ContractEventProjection,
    json: String,
}
type LiveBlockEvents = Arc<[LiveContractEvent]>;

/// The contract events of the newest block that a live subscriber has read.
#[derive(Default)]
pub struct LiveContractEvents(
    tokio::sync::Mutex<Option<(u64, HashOf<BlockHeader>, LiveBlockEvents)>>,
);

impl LiveContractEvents {
    /// The events committed at `height` in execution order.
    ///
    /// Subscribers of one block wait here for its single read, which a node without free query
    /// memory delays. A failed read is not kept.
    async fn at(&self, app: &SharedAppState, height: u64) -> Result<LiveBlockEvents> {
        let hash = app
            .state
            .committed_block_hash_at_height(height)
            .ok_or_else(|| conversion_error("contract event anchor is unavailable".into()))?;
        let mut newest = self.0.lock().await;
        if let Some((_, _, events)) = newest
            .as_ref()
            .filter(|(known, known_hash, _)| (*known, *known_hash) == (height, hash))
        {
            return Ok(Arc::clone(events));
        }
        let owner = loop {
            if let Ok(owner) = HistoryProducerOwner::stream_read(app).await {
                break owner;
            }
            tokio::time::sleep(STREAM_READ_RETRY).await;
        };
        let state = Arc::clone(&app.state);
        let read = crate::panic_recovery::spawn_blocking_recoverable(move || {
            owner.scope(|| live_events_at(&state, height, hash))
        });
        let events = crate::panic_recovery::join_recoverable(read)
            .await
            .map_err(|error| conversion_error(error.to_string()))??;
        // A subscriber that is behind must not displace the block the others need next.
        if newest.as_ref().is_none_or(|(known, ..)| *known <= height) {
            *newest = Some((height, hash, Arc::clone(&events)));
        }
        Ok(events)
    }
}

fn live_events_at(
    state: &CoreState,
    height: u64,
    hash: HashOf<BlockHeader>,
) -> Result<LiveBlockEvents> {
    let height = usize::try_from(height).map_err(|_| history_capacity_error())?;
    project_contract_events(state, height, height, hash, live_event).map(Arc::from)
}

fn live_event(
    block: &SignedBlock,
    output: &iroha_data_model::block::execution_output::ExecutionOutputV1,
    emission: &iroha_data_model::smart_contract::event::ContractEmissionV1,
    projection: ContractEventProjection,
) -> Result<LiveContractEvent> {
    let json = norito::json::to_json(&contract_event_projection_to_json_value(&projection))
        .map_err(|error| conversion_error(error.to_string()))?;
    Ok(LiveContractEvent {
        scope: ContractEmissionScope::of(block, output, emission),
        projection,
        json,
    })
}

struct ContractEventsSseState {
    app: SharedAppState,
    authorization: crate::stream_read_authorization::ToriiStreamReadAuthorization,
    query: ContractEventGetParams,
    /// The block being delivered and the position of its next event.
    current: Option<(LiveBlockEvents, usize)>,
    next_height: Option<u64>,
    authorization_interval: tokio::time::Interval,
    terminal: bool,
}

impl ContractEventsSseState {
    /// The next event of the current block that this subscriber asked for and may read.
    fn next_event(&mut self) -> Option<SseEvent> {
        let (events, position) = self.current.as_mut()?;
        let visibility = self.authorization.visibility();
        while let Some(event) = events.get(*position) {
            *position += 1;
            if event.scope.allows(visibility)
                && contract_event_matches(&event.projection, &self.query)
            {
                return Some(
                    SseEvent::default()
                        .event("contract_event")
                        .data(&event.json),
                );
            }
        }
        self.current = None;
        None
    }
}

/// GET /v1/contracts/events/sse – Server-Sent Events stream of committed native contract
/// emissions.
///
/// Authorization is rechecked before every frame, from a decision refreshed whenever a block
/// commits and at least once per authorization interval. A stream waits while the node has no
/// query memory for its read; a backlog beyond the history serving limit, a revoked authorization
/// or an unreadable block ends the stream with a terminal `stream_error`.
pub fn handle_v1_contracts_events_sse(
    app: SharedAppState,
    visibility: ToriiDataspaceReadContext,
    crate::NoritoQuery(params): crate::NoritoQuery<ContractEventsSseParams>,
) -> Sse<impl futures::Stream<Item = Result<SseEvent, Infallible>>> {
    contract_events_stream(
        app,
        visibility,
        contract_event_query_from_sse_params(&params),
        app_query_limits().max_fetch_size.max(1),
    )
}

fn contract_events_stream(
    app: SharedAppState,
    visibility: ToriiDataspaceReadContext,
    query: ContractEventGetParams,
    maximum_backlog: u64,
) -> Sse<impl futures::Stream<Item = Result<SseEvent, Infallible>>> {
    // Events up to the height published at admission belong to history pages. Genesis is only
    // readable once its successor is committed and executes no contract call.
    let next_height = u64::try_from(app.state.committed_height())
        .ok()
        .and_then(|admitted| admitted.checked_add(1))
        .map(|next| next.max(2));
    let mut authorization_interval = tokio::time::interval(STREAM_AUTHORIZATION_CHECK_INTERVAL);
    authorization_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let stream = stream::unfold(
        ContractEventsSseState {
            app,
            authorization: crate::stream_read_authorization::ToriiStreamReadAuthorization::new(
                visibility,
            ),
            query,
            current: None,
            next_height,
            authorization_interval,
            terminal: false,
        },
        move |mut state| async move {
            use crate::stream_read_authorization::StreamAuthorization as _;
            if state.terminal {
                return None;
            }
            let end = loop {
                if !state.authorization.authorization_is_current() {
                    break stream_authorization_revoked_event();
                }
                if let Some(event) = state.next_event() {
                    return Some((Ok(event), state));
                }
                let Some(height) = state.next_height else {
                    break unreadable_event(&history_capacity_error());
                };
                let source = Arc::clone(&state.app.state);
                tokio::select! {
                    () = source.wait_for_committed_height(height) => {
                        let tip = u64::try_from(source.committed_height()).unwrap_or(u64::MAX);
                        if tip.saturating_sub(height) >= maximum_backlog {
                            break stream_error_event(
                                "stream_lagged",
                                "The contract event stream exceeded its bounded backlog and cannot replay it.",
                                None,
                            );
                        }
                        let app = Arc::clone(&state.app);
                        let read = detached_stream_read(
                            &mut state.authorization,
                            &mut state.authorization_interval,
                            async move { app.live_contract_events.at(&app, height).await },
                        );
                        match read.await {
                            Some(Ok(events)) => {
                                state.current = Some((events, 0));
                                state.next_height = height.checked_add(1);
                            }
                            Some(Err(error)) => {
                                iroha_logger::warn!(%error, height, "contract event stream read failed");
                                break unreadable_event(&error);
                            }
                            None => break stream_authorization_revoked_event(),
                        }
                    }
                    _ = state.authorization_interval.tick() => {
                        if !state.authorization.revalidate() {
                            break stream_authorization_revoked_event();
                        }
                    }
                }
            };
            state.current = None;
            state.terminal = true;
            Some((Ok(end), state))
        },
    );
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("heartbeat"),
    )
}

fn unreadable_event(error: &Error) -> SseEvent {
    let (code, message) = if matches!(
        error,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            QueryExecutionFail::CapacityLimit
        ))
    ) {
        (
            "stream_history_capacity",
            "Contract event history is temporarily beyond local capacity; reconnect to retry.",
        )
    } else {
        (
            "stream_history_unavailable",
            "Canonical contract event history is unavailable or exceeds its serving limits.",
        )
    };
    stream_error_event(code, message, None)
}

#[cfg(test)]
#[path = "contract_events_sse_tests.rs"]
mod tests;
