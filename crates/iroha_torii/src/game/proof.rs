//! One public session's original execution bytes under the current Global keyed State.
//! There is no client-supplied State selector and no general row-reader authorization.

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, HeaderValue, Uri},
    response::{IntoResponse, Response as AxResponse},
};
use iroha_allocation::AllocationBudget;
use iroha_core::state::{StateReadOnly as _, StorageReadOnly as _, WorldReadOnly as _};
use iroha_crypto::Hash;
use iroha_data_model::{
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_JOURNAL_BYTES, NativeFinalityLimits,
    },
    sumeragi_finality::MAX_STATE_ROWS_FRAME_BYTES_V1,
};

use crate::{
    Error, FINALITY_HEAVY_QUERY_RATE_COST, QueryFanoutMemoryReservation, SharedAppState,
    acquire_query_admission, check_access_enforced_with_cost, conversion_error,
    native_projection_response::view_after_busy, negotiate_heavy_query_response_format,
    proof_response_with_exact_egress_bounded, routing, utils::ResponseFormat,
};

const ROUTE: &str = iroha_torii_shared::route_catalog::core::GAME_SESSION_PROOF.path();

fn unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "game_session_proof_unavailable",
        message: "The current certified keyed game session is unavailable.".into(),
    }
}

/// Public proof for exactly the same game session as the by-id read.
pub(crate) async fn handler(
    State(app): State<SharedAppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: HeaderMap,
    uri: Uri,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
) -> Result<AxResponse, Error> {
    check_access_enforced_with_cost(
        &app,
        &headers,
        Some(remote.ip()),
        ROUTE,
        true,
        FINALITY_HEAVY_QUERY_RATE_COST,
    )
    .await?;
    if uri.query().is_some() {
        return Err(conversion_error(
            "game session proof takes no query parameters".into(),
        ));
    }
    let id: Hash = id
        .parse()
        .map_err(|_| conversion_error("invalid session hash".into()))?;
    if app.state.authenticated_root_scope()
        != Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    {
        return Err(unavailable());
    }
    let format = match negotiate_heavy_query_response_format(&headers) {
        Ok(format) => format,
        Err(response) => return Ok(response),
    };
    let admission = acquire_query_admission(app.as_ref(), true).await?;
    let bytes = app.query_fanout_working_set_bytes;
    let capacity = crate::native_projection_response::capacity;
    let memory = crate::acquire_query_pool_credit(&app, bytes)
        .await
        .ok_or_else(capacity)?;
    let memory = QueryFanoutMemoryReservation::new(memory);
    let budget = AllocationBudget::new(bytes);
    let maximum = app
        .torii_proxy_max_response_bytes
        .min(MAX_STATE_ROWS_FRAME_BYTES_V1);
    let state = app.state.clone();
    let waiters = app.auth_publication_waiters.clone();
    let deadline = std::time::Instant::now() + crate::query_admission_remaining(&app);
    let response =
        routing::run_admitted_blocking(admission, "game session proof worker failed", move || {
            // Match the bounded native source and egress policy of the signed
            // State proof route. Retain the request credit through body release.
            let unit = bytes / 8;
            let limits = NativeFinalityLimits {
                block_bytes: unit.min(NATIVE_FINALITY_MAX_BLOCK_BYTES),
                journal_bytes: (unit * 2).min(NATIVE_FINALITY_MAX_JOURNAL_BYTES),
                block_count: 8,
                allocated_bytes: unit * 4,
            };
            let decode_limits = limits.decode_limits().map_err(|_| capacity())?;
            let _source = budget
                .try_reserve_bytes(limits.journal_bytes + limits.allocated_bytes)
                .map_err(|_| capacity())?;
            let view = view_after_busy(&state, &waiters, deadline)
                .map_err(crate::native_projection_response::view_error)?;
            if !iroha_core::runtime::keyed_state::selected(view.world().runtime_selection()) {
                return Err(unavailable());
            }
            // Invitation games are unlisted but have the same existing exact-id
            // visibility. A missing session does not produce an absence proof.
            let table = with_game_sessions!(view.world(), |sessions, table| {
                let Some(session) = sessions.get(&id) else {
                    return Ok(axum::http::StatusCode::NOT_FOUND.into_response());
                };
                if session.session_id != id || &session.network_id != view.network_id() {
                    return Err(unavailable());
                }
                table
            });
            let height = u64::try_from(view.height()).map_err(|_| unavailable())?;
            let tip = norito::core::with_decode_limits_scope(decode_limits, || {
                crate::native_projection_response::current_global_tip(
                    &view,
                    height,
                    limits,
                    unavailable,
                )
            })?;

            let _selector = budget
                .try_reserve_bytes(table.len() + Hash::LENGTH)
                .map_err(|_| capacity())?;
            let mut key = Vec::with_capacity(Hash::LENGTH);
            norito::codec::encode_adaptive_into(&id, &mut key).map_err(|_| unavailable())?;
            let keys = [(table.to_owned(), key)];
            // State rejoins the independently certified block hash and result to
            // the publication in this same view. An unsupported profile fails.
            let proof = state
                .keyed_state_rows(view, &tip, &keys, &budget)
                .map_err(|_| unavailable())?;
            let [row] = proof.rows.as_slice() else {
                return Err(unavailable());
            };
            if proof.height != height
                || proof.block_hash != tip.block_hash()
                || row.position.table != table
                || row.position.key != keys[0].1
            {
                return Err(unavailable());
            }
            // The certified execution precedes the publication tail. Release
            // only bytes identical to the exact public-by-id representation
            // at that same decision, without buffering a second session.
            let public = view_after_busy(&state, &waiters, deadline)
                .map_err(crate::native_projection_response::view_error)?;
            if u64::try_from(public.height()).ok() != Some(height)
                || public.block_hashes().last() != Some(&proof.block_hash)
                || !iroha_core::runtime::keyed_state::selected(public.world().runtime_selection())
            {
                return Err(unavailable());
            }
            let original = row.value.as_deref().ok_or_else(unavailable)?;
            with_game_sessions!(public.world(), |sessions, current_table| {
                if current_table != table {
                    return Err(unavailable());
                }
                let session = sessions.get(&id).ok_or_else(unavailable)?;
                norito::codec::verify_exact_payload(session, original)
                    .map_err(|_| unavailable())?;
            });
            drop(public);
            let mut body =
                crate::native_projection_response::encode(&*proof, format, maximum, &budget)?;
            let unread = memory.unread();
            body.memory = Some(memory);
            let mut response = AxResponse::new(Body::from(Bytes::from_owner(body)));
            response.extensions_mut().insert(unread);
            response.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static(match format {
                    ResponseFormat::Norito => "application/x-norito",
                    ResponseFormat::Json => "application/json",
                }),
            );
            Ok(response)
        })
        .await?;
    proof_response_with_exact_egress_bounded(
        app.as_ref(),
        &headers,
        Some(remote.ip()),
        ROUTE,
        response,
        true,
        maximum,
    )
    .await
}
