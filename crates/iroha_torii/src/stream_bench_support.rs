//! Admission-free entry points for the streaming benchmarks
//! (`benches/stream_fanout.rs`).
//!
//! Every function here runs the production stream implementation and omits
//! only network admission (authentication, rate limits and the caller's
//! data space visibility lookup), so the benchmarks measure the per-subscriber
//! delivery path. The module is compiled only with the `bench` feature and is
//! never part of a shipping node.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::ws::WebSocket,
    response::{IntoResponse as _, Response},
};
use iroha_core::{
    EventsSender,
    kura::Kura,
    state::{AllocationBudget, State},
};
use iroha_data_model::events::{EventBox, pipeline::TransactionEvent};

use crate::{
    routing::DataspaceReadVisibility,
    stream_read_authorization::{
        BlockTransactionScopes, EventHistoryResult, EventStreamScope, ScopedEventScope,
        StreamAuthorization, filter_event_for_visibility, transaction_event_scope,
    },
};

/// A reader that is always authorized and sees every event without
/// resolving its scope.
struct Unrestricted;

impl StreamAuthorization for Unrestricted {
    fn authorization_is_current(&mut self) -> bool {
        true
    }

    fn revalidate(&mut self) -> bool {
        true
    }
}

impl EventStreamScope for Unrestricted {
    fn filter_event(&mut self, event: EventBox) -> EventHistoryResult<Option<EventBox>> {
        Ok(Some(event))
    }
}

/// A reader holding `CanReadAllLedgerData` whose events are scoped exactly as
/// a production event stream scopes them: each transaction event resolves its
/// committed data space scope from the block store before it is allowed.
struct GlobalReader {
    kura: Arc<Kura>,
    budget: AllocationBudget,
    visibility: DataspaceReadVisibility,
    transactions: Option<BlockTransactionScopes>,
}

impl GlobalReader {
    fn new(kura: Arc<Kura>, budget: AllocationBudget) -> Self {
        Self {
            kura,
            budget,
            visibility: DataspaceReadVisibility::new(BTreeSet::new(), true),
            transactions: None,
        }
    }
}

impl StreamAuthorization for GlobalReader {
    fn authorization_is_current(&mut self) -> bool {
        true
    }

    fn revalidate(&mut self) -> bool {
        true
    }
}

impl EventStreamScope for GlobalReader {
    fn filter_event(&mut self, event: EventBox) -> EventHistoryResult<Option<EventBox>> {
        filter_event_for_visibility(
            &self.kura,
            &self.budget,
            &self.visibility,
            &mut self.transactions,
            event,
        )
    }
}

/// Serve one block stream as `/v1/blocks/stream` does after admission.
///
/// # Errors
/// Returns the stream's terminal error, as the production handler does.
pub async fn blocks_ws(
    kura: Arc<Kura>,
    state: Arc<State>,
    socket: WebSocket,
    message_timeout: Duration,
) -> eyre::Result<()> {
    let budget = state.ivm_execution_budget();
    crate::routing::block::handle_blocks_stream(
        kura,
        state,
        budget,
        socket,
        message_timeout,
        Unrestricted,
    )
    .await
}

/// Serve one event stream as `/v1/events/ws` does after admission, from a
/// receiver subscribed before the upgrade.
///
/// # Errors
/// Returns the stream's terminal error, as the production handler does.
pub async fn events_ws(
    receiver: tokio::sync::broadcast::Receiver<EventBox>,
    socket: WebSocket,
    message_timeout: Duration,
) -> eyre::Result<()> {
    crate::routing::event::handle_events_stream_with_receiver(receiver, socket, message_timeout)
        .await
}

/// Build one `/v1/events/sse` response with an optional `filter` parameter
/// for a reader that sees every event; with `kura`, the reader is a global
/// reader whose transaction events resolve their data space scope as in
/// production.
///
/// # Errors
/// Returns the filter rejection of the production handler.
pub fn events_sse(
    events: &EventsSender,
    filter: Option<String>,
    kura: Option<(Arc<Kura>, AllocationBudget)>,
) -> Result<Response, crate::Error> {
    let params = crate::routing::EventsSseParams { filter };
    match kura {
        Some((kura, budget)) => crate::routing::handle_v1_events_sse_with_scope(
            events,
            &params,
            GlobalReader::new(kura, budget),
        )
        .map(|sse| sse.into_response()),
        None => crate::routing::handle_v1_events_sse_with_scope(events, &params, Unrestricted)
            .map(|sse| sse.into_response()),
    }
}

/// Resolve the data space scope of `events` as one event subscription does
/// for the transaction events of a block it has not seen yet, and return how
/// many of them are attributed to data spaces.
///
/// # Errors
/// Returns the block-history refusal of the production path.
pub fn transaction_event_scopes(
    kura: &Kura,
    budget: &AllocationBudget,
    events: &[TransactionEvent],
) -> EventHistoryResult<usize> {
    let mut block_scopes = None;
    let mut scoped = 0;
    for event in events {
        if matches!(
            transaction_event_scope(kura, event, budget, &mut block_scopes)?,
            ScopedEventScope::Dataspaces(_)
        ) {
            scoped += 1;
        }
    }
    Ok(scoped)
}

/// Point the webhook store at `data_dir` and load it.
///
/// # Errors
/// Returns the storage error of webhook persistence.
pub fn init_webhook_storage(data_dir: PathBuf) -> std::io::Result<()> {
    crate::data_dir::set_base_dir(data_dir);
    crate::webhook::init_persistence()
}

/// Register one active webhook and return the HTTP status of the registration.
pub async fn register_webhook(
    url: &str,
    filter: Option<crate::filter::FilterExpr>,
) -> axum::http::StatusCode {
    crate::webhook::handle_create_webhook(crate::utils::extractors::JsonOnly(
        crate::webhook::WebhookCreate {
            url: url.to_owned(),
            secret: None,
            active: true,
            filter,
        },
    ))
    .await
    .status()
}

/// Offer one event to the webhook queue as the ingest worker does.
pub fn ingest_webhook_event(event: &EventBox) {
    crate::webhook::enqueue_event_for_matching_webhooks(event, "application/json");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrestricted_reader_is_authorized_and_sees_every_event() {
        let mut reader = Unrestricted;
        assert!(reader.authorization_is_current());
        assert!(reader.revalidate());
        let event = EventBox::PipelineBatch(Vec::new());
        assert_eq!(reader.filter_event(event.clone()).unwrap(), Some(event));
    }

    fn queued_transaction() -> TransactionEvent {
        TransactionEvent {
            hash: iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
                [7; iroha_crypto::Hash::LENGTH],
            )),
            block_height: None,
            lane_id: iroha_model_base::topology::LaneId::SINGLE,
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(1),
            status: iroha_data_model::events::pipeline::TransactionStatus::Queued,
        }
    }

    #[test]
    fn global_reader_sees_unattributed_events() {
        use iroha_data_model::events::pipeline::PipelineEventBox;
        let kura = Kura::blank_kura_for_testing();
        let mut reader = GlobalReader::new(kura, AllocationBudget::new(1 << 20));
        assert!(reader.authorization_is_current());
        assert!(reader.revalidate());
        let event = EventBox::Pipeline(PipelineEventBox::Transaction(queued_transaction()));
        assert_eq!(reader.filter_event(event.clone()).unwrap(), Some(event));
    }

    #[test]
    fn transaction_event_scopes_counts_only_attributed_events() {
        let kura = Kura::blank_kura_for_testing();
        let budget = AllocationBudget::new(1 << 20);
        assert_eq!(transaction_event_scopes(&kura, &budget, &[]).unwrap(), 0);
        // A queued transaction has no committed block, so no data space.
        assert_eq!(
            transaction_event_scopes(&kura, &budget, &[queued_transaction()]).unwrap(),
            0
        );
    }
}
