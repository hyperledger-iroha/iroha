//! Check proof filtering over a local WebSocket connection.
#![cfg(all(feature = "app_api", feature = "ws_integration_tests"))]
use crate::proof_events;
use axum::{Router, routing::get};
use futures_util::{SinkExt as _, StreamExt as _};
use proof_events::ProofEventFixture;
use std::{io::ErrorKind, time::Duration};
use tokio::{
    net::TcpListener,
    time::{Instant, timeout_at},
};
use tokio_tungstenite::tungstenite::Message;
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn ws_proof_json_integration() {
    use iroha_data_model::{
        events::{EventBox, data::proof::ProofEvent, stream::EventMessage},
        prelude::DataEvent,
    };
    // Setup broadcast sender and WS route
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(16).0;
    let app = Router::new().route(
        "/ws",
        get({
            let events = events.clone();
            move |ws: axum::extract::ws::WebSocketUpgrade| async move {
                ws.on_upgrade(move |ws| async move {
                    let _ = iroha_torii::handle_events_stream(events, ws).await;
                })
            }
        }),
    );
    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return,
        Err(e) => panic!("tcp bind failed: {e}"),
    };
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // Connect client
    let (mut ws_stream, _resp) =
        match tokio_tungstenite::connect_async(format!("ws://{addr}/ws")).await {
            Ok(pair) => pair,
            Err(tokio_tungstenite::tungstenite::Error::Io(io_err))
                if io_err.kind() == ErrorKind::PermissionDenied =>
            {
                return;
            }
            Err(e) => panic!("ws connect failed: {e}"),
        };
    // Send EventSubscriptionRequest (Any + proof backend filter)
    let sub = iroha_data_model::events::stream::EventSubscriptionRequest {
        filters: vec![iroha_data_model::events::EventFilterBox::Data(
            iroha_data_model::prelude::DataEventFilter::Any,
        )],
        proof_backend: Some(vec!["pipa-r/pasta".into()]),
        proof_call_hash: None,
        proof_envelope_hash: None,
    };
    let sub_bytes = norito::to_bytes(&sub).expect("subscription encode");
    ws_stream
        .send(tokio_tungstenite::tungstenite::Message::Binary(
            sub_bytes.into(),
        ))
        .await
        .unwrap();
    // Finishing the client write does not establish that the upgrade task
    // has subscribed to the broadcast channel. Wait for that receiver before
    // publishing either event, with one deadline for the whole exchange.
    let deadline = Instant::now() + Duration::from_secs(30);
    timeout_at(deadline, async {
        while events.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("events stream did not subscribe");
    // Send one non-matching backend followed by a matching backend.
    let ev_bad = ProofEventFixture::new("groth16", [0x20; 32])
        .without_vk()
        .verified();
    events
        .send(ev_bad)
        .expect("events stream subscriber to be ready for non-matching backend");
    let ev_ok = ProofEventFixture::new("pipa-r/pasta", [0x21; 32])
        .with_vk("vk", [0x55; 32])
        .with_envelope_hash(Some([0x20; 32]))
        .verified();
    events
        .send(ev_ok)
        .expect("events stream subscriber to be ready for matching backend");
    // Read frames until we get a ProofVerified event (wire may be JSON text or Norito binary).
    let mut matched = false;
    while let Some(msg) = timeout_at(deadline, ws_stream.next())
        .await
        .expect("timed out waiting for a matching proof event")
    {
        match msg.expect("ws message") {
            Message::Text(s) => {
                let v: norito::json::Value = norito::json::from_str(&s).expect("json parse");
                if v.get("event").and_then(|x| x.as_str()) == Some("ProofVerified") {
                    assert_eq!(
                        v.get("backend").and_then(|x| x.as_str()),
                        Some("pipa-r/pasta")
                    );
                    matched = true;
                    break;
                }
            }
            Message::Binary(bytes) => {
                let EventMessage(event) = norito::decode_from_bytes(&bytes).expect("event message");
                if let EventBox::Data(data) = event
                    && let DataEvent::Proof(ProofEvent::Verified(verified)) = data.as_ref()
                {
                    assert_eq!(verified.id.backend, "pipa-r/pasta");
                    matched = true;
                    break;
                }
            }
            Message::Close(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }
    assert!(matched, "proof verified event");
}
