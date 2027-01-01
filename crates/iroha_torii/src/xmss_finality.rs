//! Bounded read-only delivery of an existing native FASTPQ-XMSS proof.

use super::*;
use iroha_core::sumeragi::finality::xmss;

pub(super) async fn proof(
    State(app): State<SharedAppState>,
    axum::extract::Path((first, last)): axum::extract::Path<(u64, u64)>,
    headers: axum::http::HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
) -> Result<AxResponse, Error> {
    const ROUTE: &str = "/v1/sumeragi/xmss/{first}/{last}";
    let _principal = validate_api_token(app.as_ref(), &headers)?.authenticated_principal();
    if !xmss::valid_range(first, last) {
        return Err(routing::conversion_error("invalid XMSS proof range".into()));
    }
    let key = rate_limit_key(
        &headers,
        Some(remote.ip()),
        ROUTE,
        app.authenticated_api_token_principal(&headers),
    );
    rate_limit_requests_with_cost(&app, &key, FINALITY_HEAVY_QUERY_RATE_COST).await?;
    let admission = acquire_query_admission(app.as_ref(), true).await?;
    let state = app.state.clone();
    let root = app.kura.store_root();
    let response =
        routing::run_admitted_blocking(admission, "XMSS archive reader failed", move || {
            let missing = || Error::AppNotFound {
                code: "xmss_proof_unavailable",
                message: "no completed XMSS proof for this interval".into(),
            };
            if last > state.committed_height() as u64 {
                return Err(missing());
            }
            let bytes = xmss::read_proof(&root, *state.network_id_ref(), first, last)
                .map_err(|_| missing())?;
            Ok((
                [
                    (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
                    (axum::http::header::CACHE_CONTROL, "no-store"),
                ],
                bytes,
            )
                .into_response())
        })
        .await?;
    proof_response_with_exact_egress(
        app.as_ref(),
        &headers,
        Some(remote.ip()),
        ROUTE,
        response,
        true,
    )
    .await
}
