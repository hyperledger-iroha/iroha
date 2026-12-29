//! Signed, read-only observations of SORA Parliament economic records.

use std::net::SocketAddr;

use super::{account_reads::NoQueryV1, parse_exact_lower_hex32_path};
use crate::{
    Error, NoritoStringQuery, SharedAppState, app_auth::VerifiedCanonicalRequest, check_access,
};
use axum::{
    extract::{ConnectInfo, Extension, Path, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use iroha_core::{smartcontracts::isi::producer_finance, state::StateReadOnly as _};
use iroha_data_model::{
    ValidationFail,
    governance::economics::{
        RefusalV1, frame,
        reads::{
            DocketV1, FacilityReadV1, OrderReadV1, ParticipationReadV1, PetitionReadV1,
            ReceiptReadV1,
        },
    },
};
use iroha_torii_shared::route_catalog::runtime_governance as routes;

fn unavailable(_: RefusalV1) -> Error {
    Error::Query(ValidationFail::InternalError(
        "unavailable economic observation".into(),
    ))
}

fn response<T: norito::NoritoSerialize>(value: &T) -> Result<Response, Error> {
    let bytes = frame(value).map_err(unavailable)?;
    Ok((
        [
            (header::CONTENT_TYPE, crate::utils::NORITO_MIME_TYPE),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// Return the current terms and balances without personal material.
pub(crate) async fn facility(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_FACILITY.path().trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic facility", &id)?;
    let view = app.state.query_view();
    let row = producer_finance::summary(view.world(), id).map_err(unavailable)?;
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    response(&FacilityReadV1::project(*view.network_id(), height, id, row).map_err(unavailable)?)
}

/// Read one public servicing position, using the committed height for arrears.
pub(crate) async fn order(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_ORDER.path().trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic order", &id)?;
    let view = app.state.query_view();
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    let row = producer_finance::order_status(view.world(), id, height).map_err(unavailable)?;
    response(&OrderReadV1::project(*view.network_id(), height, id, row).map_err(unavailable)?)
}

/// Return the public part of one operation receipt, never the sealed civic transfer.
pub(crate) async fn receipt(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_RECEIPT.path().trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic operation", &id)?;
    let view = app.state.query_view();
    let row = producer_finance::receipt(view.world(), id).map_err(unavailable)?;
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    response(&ReceiptReadV1::project(*view.network_id(), height, id, row).map_err(unavailable)?)
}

/// Read a case without publishing any accreditation or authorship rows.
pub(crate) async fn petition(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path((facility, case)): Path<(String, String)>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_PETITION.path().trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let facility = parse_exact_lower_hex32_path("economic facility", &facility)?;
    let case = parse_exact_lower_hex32_path("economic petition", &case)?;
    let view = app.state.query_view();
    let civic = producer_finance::civic_observation(view.world(), facility).map_err(unavailable)?;
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    let docket = if let Some(state) = civic
        && let Some(status) = state.petition_status(case)
    {
        let filing = state
            .filing(case)
            .ok_or_else(|| unavailable(RefusalV1::Evidence))?;
        let publications = state
            .publications(case)
            .ok_or_else(|| unavailable(RefusalV1::Evidence))?;
        Some(DocketV1 {
            status: status.clone(),
            evidence: filing.evidence,
            materials: publications.iter().map(|(_, item)| *item).collect(),
        })
    } else {
        None
    };
    let response_body = PetitionReadV1 {
        network: *view.network_id(),
        height,
        facility,
        case,
        docket,
    };
    if !response_body.matches(view.network_id(), facility, case) {
        return Err(unavailable(RefusalV1::Evidence));
    }
    response(&response_body)
}

/// Return an aggregate civic report after applying both publication thresholds.
pub(crate) async fn participation(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_PARTICIPATION
        .path()
        .trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic facility", &id)?;
    let view = app.state.query_view();
    let civic = producer_finance::civic_observation(view.world(), id).map_err(unavailable)?;
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    let report = civic
        .ok_or(RefusalV1::Closed)
        .and_then(|state| state.participation_report());
    response(
        &ParticipationReadV1::project(*view.network_id(), height, id, report)
            .map_err(unavailable)?,
    )
}
