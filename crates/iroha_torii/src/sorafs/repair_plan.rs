//! Certified, operator-authenticated planning for a lost SoraFS copy.

use super::{
    authority_auth::{AuthorityRequestRejection, require_controller_authority},
    publisher::canonical_response,
};
use crate::{SharedAppState, app_auth::VerifiedCanonicalRequest};
use axum::{
    Extension,
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use iroha_core::state::{StateReadOnly as _, WorldReadOnly as _};

/// Derive an unsigned recovery instruction using the time, ticket and
/// provider permissions of the same certified cut. Never invoke a signer.
pub async fn plan_recovery(
    State(state): State<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    body: Bytes,
) -> Response {
    let permit = match crate::acquire_query_admission(state.as_ref(), true).await {
        Ok(permit) => permit,
        Err(error) => return error.into_response(),
    };
    let result = crate::panic_recovery::join_recoverable(
        crate::panic_recovery::spawn_blocking_recoverable(move || {
            let _permit = permit;
            let ticket: sorafs_manifest::repair::RepairTicketId =
                norito::decode_canonical_with_limits(
                    &body,
                    norito::DecodeLimits::new(256, 4096, 4096, 16384, 16),
                )
                .map_err(|_| StatusCode::BAD_REQUEST)?;
            ticket.validate().map_err(|_| StatusCode::BAD_REQUEST)?;
            let view = state.state.view();
            require_controller_authority(view.world().runtime_selection(), &verified).map_err(
                |error| match error {
                    AuthorityRequestRejection::UnsupportedSelection => {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                    AuthorityRequestRejection::DelegatedSigningKey => StatusCode::FORBIDDEN,
                },
            )?;
            let hash = view
                .latest_block_hash()
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            let height =
                u64::try_from(view.height()).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            iroha_core::query::signer_finality::verify_signer_finality_v1(
                &view,
                height,
                *hash.as_ref(),
            )
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let time = view
                .latest_block_creation_time()
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            let issued =
                u64::try_from(time.as_millis()).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let order = iroha_core::smartcontracts::isi::sorafs::plan_replication_recovery(
                view.world(),
                &verified.account,
                &ticket.0,
                issued,
            )
            .map_err(|_| StatusCode::CONFLICT)?;
            canonical_response(&order, 64 * 1024)
        }),
    )
    .await;
    match result {
        Ok(Ok(response)) => response,
        Ok(Err(status)) => status.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(test)]
mod tests;
