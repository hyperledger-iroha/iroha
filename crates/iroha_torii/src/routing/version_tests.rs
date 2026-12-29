use super::*;
use http_body_util::BodyExt as _;
use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
#[tokio::test]
async fn handle_version_reports_unavailable_without_genesis() {
    let state = Arc::new(CoreState::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let response = handle_version(state).await;
    let (parts, body) = response.into_parts();
    assert_eq!(parts.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("text/plain; charset=utf-8"),
    );
    let body_bytes = body.collect().await.unwrap().to_bytes();
    assert_eq!(
        std::str::from_utf8(&body_bytes).unwrap(),
        "genesis not applied"
    );
}
