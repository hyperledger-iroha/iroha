use super::*;
use axum::body::Body;
use axum::response::IntoResponse as _;
use http_body_util::BodyExt as _;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    events::{
        EventBox,
        pipeline::{PipelineEventBox, TransactionEvent, TransactionStatus},
    },
    nexus::{DataSpaceId, LaneId},
    transaction::SignedTransaction,
};
use tokio::time::{Duration, timeout};
async fn next_sse_chunk(body: &mut Body) -> String {
    let frame = timeout(Duration::from_secs(1), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let data = frame.into_data().unwrap();
    std::str::from_utf8(&data).unwrap().to_owned()
}
fn queued_transaction_event(byte: u8) -> EventBox {
    let hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([byte; Hash::LENGTH]));
    EventBox::Pipeline(PipelineEventBox::Transaction(TransactionEvent {
        hash,
        block_height: None,
        lane_id: LaneId::new(0),
        dataspace_id: DataSpaceId::new(0),
        status: TransactionStatus::Queued,
    }))
}
#[tokio::test]
async fn sse_stream_expands_pipeline_batches() {
    let events: EventsSender = tokio::sync::broadcast::channel(8).0;
    let params = EventsSseParams { filter: None };
    let sse = handle_v1_events_sse(events.clone(), crate::NoritoQuery(params)).unwrap();
    let response = sse.into_response();
    let mut body = response.into_body();
    let hash =
        HashOf::<SignedTransaction>::from_untyped_unchecked(Hash::prehashed([0x11; Hash::LENGTH]));
    let batch = EventBox::PipelineBatch(vec![PipelineEventBox::Transaction(TransactionEvent {
        hash,
        block_height: None,
        lane_id: LaneId::new(0),
        dataspace_id: DataSpaceId::new(0),
        status: TransactionStatus::Queued,
    })]);
    events.send(batch).unwrap();
    let payload = next_sse_chunk(&mut body).await;
    let data_line = payload
        .lines()
        .find(|line| line.starts_with("data: "))
        .unwrap();
    let json = data_line.trim_start_matches("data: ").trim();
    let value: norito::json::Value = norito::json::from_str(json).unwrap();
    assert!(matches!(value, norito::json::Value::Object(_)));
}
#[tokio::test]
async fn sse_stream_preserves_pipeline_batch_order() {
    let events: EventsSender = tokio::sync::broadcast::channel(8).0;
    let sse = handle_v1_events_sse(
        events.clone(),
        crate::NoritoQuery(EventsSseParams { filter: None }),
    )
    .unwrap();
    let mut body = sse.into_response().into_body();
    events
        .send(EventBox::PipelineBatch(vec![
            match queued_transaction_event(0x31) {
                EventBox::Pipeline(event) => event,
                _ => unreachable!(),
            },
            match queued_transaction_event(0x32) {
                EventBox::Pipeline(event) => event,
                _ => unreachable!(),
            },
        ]))
        .unwrap();
    let first = next_sse_chunk(&mut body).await;
    let second = next_sse_chunk(&mut body).await;
    assert!(first.contains(&Hash::prehashed([0x31; Hash::LENGTH]).to_string()));
    assert!(second.contains(&Hash::prehashed([0x32; Hash::LENGTH]).to_string()));
}
#[tokio::test]
async fn sse_lag_is_machine_readable_and_terminal() {
    let events: EventsSender = tokio::sync::broadcast::channel(1).0;
    let sse = handle_v1_events_sse(
        events.clone(),
        crate::NoritoQuery(EventsSseParams { filter: None }),
    )
    .unwrap();
    let mut body = sse.into_response().into_body();
    events.send(queued_transaction_event(0x41)).unwrap();
    events.send(queued_transaction_event(0x42)).unwrap();
    let error_frame = next_sse_chunk(&mut body).await;
    assert!(error_frame.contains("event: stream_error"));
    let data = error_frame
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    let value: norito::json::Value = norito::json::from_str(data).unwrap();
    assert_eq!(value["code"].as_str(), Some("stream_lagged"));
    assert_eq!(value["dropped_messages"].as_u64(), Some(1));
    assert_eq!(value["replay_available"].as_bool(), Some(false));
    let terminal = timeout(Duration::from_secs(1), body.frame()).await.unwrap();
    assert!(terminal.is_none());
}
#[tokio::test]
async fn sse_idle_stream_emits_heartbeat_comment() {
    let events: EventsSender = tokio::sync::broadcast::channel(1).0;
    let sse = handle_v1_events_sse(
        events.clone(),
        crate::NoritoQuery(EventsSseParams { filter: None }),
    )
    .unwrap();
    let mut body = sse.into_response().into_body();
    let heartbeat = next_sse_chunk(&mut body).await;
    assert_eq!(heartbeat, ": heartbeat\n\n");
}
#[tokio::test]
async fn sse_source_shutdown_is_machine_readable_and_terminal() {
    let events: EventsSender = tokio::sync::broadcast::channel(1).0;
    let sse = handle_v1_events_sse(
        events.clone(),
        crate::NoritoQuery(EventsSseParams { filter: None }),
    )
    .unwrap();
    let mut body = sse.into_response().into_body();
    drop(events);
    let error_frame = next_sse_chunk(&mut body).await;
    assert!(error_frame.contains("event: stream_error"));
    assert!(error_frame.contains("\"code\":\"stream_source_closed\""));
    let terminal = timeout(Duration::from_secs(1), body.frame()).await.unwrap();
    assert!(terminal.is_none());
}
#[tokio::test]
async fn resume_rejection_uses_native_sse_error_contract() {
    let response = stream_resume_unsupported_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response
            .extensions()
            .get::<crate::ReviewedProtocolNativeError>(),
        Some(&crate::ReviewedProtocolNativeError::StreamResumeUnsupported)
    );
    assert!(
        response
            .extensions()
            .get::<crate::utils::HttpErrorCode>()
            .is_none()
    );
    assert_eq!(
        response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/event-stream")
    );
    assert_eq!(
        response
            .headers()
            .get("x-iroha-stream-error")
            .and_then(|value| value.to_str().ok()),
        Some("stream_resume_unsupported")
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let payload = std::str::from_utf8(&body).unwrap();
    assert!(payload.contains("event: stream_error"));
    assert!(payload.contains("stream_resume_unsupported"));
    assert!(payload.contains("\"replay_available\":false"));
}
