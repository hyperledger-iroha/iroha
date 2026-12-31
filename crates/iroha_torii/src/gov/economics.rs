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
            CampaignBackingV1, DocketV1, FacilityReadV1, InvitationAssignmentV1, MandateReadV1,
            OrderReadV1, OwnParticipationReadV1, OwnParticipationV1, ParticipationReadV1,
            PetitionReadV1, ReceiptReadV1,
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

/// Return public financial balances and only the signing viewer's claimable income.
pub(crate) async fn facility(
    State(app): State<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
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
    let mut observed = FacilityReadV1::project(
        *view.network_id(),
        height,
        id,
        verified.account.clone(),
        row,
    )
    .map_err(unavailable)?;
    if observed.head.is_some() {
        observed.claimable = producer_finance::claimable(view.world(), id, &verified.account)
            .map_err(unavailable)?;
    }
    response(&observed)
}

/// Read one retained mandate's financial position by its exact digest.
pub(crate) async fn mandate(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_MANDATE.path().trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic mandate", &id)?;
    let view = app.state.query_view();
    let row = producer_finance::mandate_summary(view.world(), id).map_err(unavailable)?;
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    response(&MandateReadV1::project(*view.network_id(), height, id, row).map_err(unavailable)?)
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
        Some(DocketV1::project(
            status.clone(),
            filing.evidence,
            publications.iter().map(|(_, item)| *item).collect(),
            state.petition_attested_root(case),
        ))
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
        .and_then(|state| state.participation_report_at(height));
    response(
        &ParticipationReadV1::project(*view.network_id(), height, id, report)
            .map_err(unavailable)?,
    )
}

fn invitation_assignment(
    invitation: Option<(bool, bool)>,
    advance: u64,
) -> Result<Option<InvitationAssignmentV1>, RefusalV1> {
    use InvitationAssignmentV1::{Advance, Alternate, Ordinary};
    match invitation {
        None => Ok(None),
        Some((false, false)) => Ok(Some(Ordinary)),
        Some((true, false)) if advance > 0 => Ok(Some(Advance(advance))),
        Some((false, true)) => Ok(Some(Alternate)),
        Some((true, _)) => Err(RefusalV1::Evidence),
    }
}

/// Reveal only the verified caller's invitation and current experimental backing.
pub(crate) async fn own_participation(
    State(app): State<SharedAppState>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    NoritoStringQuery(NoQueryV1 {}): NoritoStringQuery<NoQueryV1>,
) -> Result<Response, Error> {
    let endpoint = routes::GOV_ECONOMIC_OWN_PARTICIPATION
        .path()
        .trim_start_matches('/');
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let id = parse_exact_lower_hex32_path("economic facility", &id)?;
    let view = app.state.query_view();
    let height = u64::try_from(view.height()).map_err(|_| unavailable(RefusalV1::Overflow))?;
    let civic = producer_finance::civic_observation(view.world(), id).map_err(unavailable)?;
    let assignment = if let Some(state) = civic
        && let Some(terms) = &state.policy().experiment
        && height < terms.erase_from
    {
        let invitation =
            invitation_assignment(state.service_invitation(&verified.account), terms.advance)
                .map_err(unavailable)?;
        let backing = state
            .proposed_registration(&verified.account, height)
            .map(|row| CampaignBackingV1 {
                principal: row.principal,
                personal: row.personal,
                withdraw_from: row.withdraw_from,
            });
        (invitation.is_some() || backing.is_some()).then_some(OwnParticipationV1 {
            campaign: terms.campaign,
            slot: terms.slot,
            service_end: terms.service_end,
            erase_from: terms.erase_from,
            invitation,
            backing,
        })
    } else {
        None
    };
    response(
        &OwnParticipationReadV1::project(
            *view.network_id(),
            height,
            id,
            verified.account,
            assignment,
        )
        .map_err(unavailable)?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_service_assignment_reports_only_the_selected_treatment() {
        use InvitationAssignmentV1::{Advance, Alternate, Ordinary};
        assert_eq!(invitation_assignment(None, 25), Ok(None));
        assert_eq!(
            invitation_assignment(Some((false, false)), 25),
            Ok(Some(Ordinary))
        );
        assert_eq!(
            invitation_assignment(Some((true, false)), 25),
            Ok(Some(Advance(25)))
        );
        assert_eq!(
            invitation_assignment(Some((false, true)), 25),
            Ok(Some(Alternate))
        );
        assert_eq!(
            invitation_assignment(Some((true, true)), 25),
            Err(RefusalV1::Evidence)
        );
        assert_eq!(
            invitation_assignment(Some((true, false)), 0),
            Err(RefusalV1::Evidence)
        );
    }
}
