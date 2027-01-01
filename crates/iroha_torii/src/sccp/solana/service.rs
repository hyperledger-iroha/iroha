//! The HTTP route, the peer transport and the committed State of a node's [`SolanaAttestor`].

use std::{net::SocketAddr, sync::Arc};

use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use iroha_core::{
    smartcontracts::isi::sccp::{
        admission::SccpAdmissionView as _, light_clients::admission_profiles, store,
    },
    state::State as ChainState,
};
use iroha_data_model::{bridge::SccpNetworkV1, sccp::deployment::SccpDeploymentV1};
use iroha_sccp::{
    light_client::SccpLcStateView as _,
    solana::{
        member::{SolanaAskerV1, SolanaMemberError},
        request::{SolanaAttestationRequestV1, SolanaAttestedV1},
        statement::{SolanaDeploymentRefV1, SolanaStatementContextV1},
    },
};
use iroha_torii_shared::route_catalog::sccp::SOLANA_ATTESTATIONS;

use super::{SolanaCollectError, SolanaCommitteeStateV1};
use crate::{Error, NoritoJson, SharedAppState};

/// Longest request body: a request names one address or one time.
pub const MAX_REQUEST_BYTES: usize = 1024;
/// Longest answer of a peer: one key and one signature, or the reason why there is none.
#[cfg(feature = "connect")]
pub const MAX_SHARE_BYTES: usize = 4 * 1024;

/// Read the current committee and the registered Solana deployments. There are none before the
/// Parliament has activated Solana's profile and registered a route.
#[must_use]
pub fn committee_state(state: &ChainState) -> Option<SolanaCommitteeStateV1> {
    let view = state.view();
    let world = view.world();
    let next_height = u64::try_from(view.height()).ok()?.checked_add(1)?;
    let genesis_hash = admission_profiles(world, next_height)
        .ok()?
        .solana?
        .genesis_hash;
    let route = store::routes::get(world, &SccpNetworkV1::SolanaMainnet)?;
    let deployments = route
        .revisions
        .values()
        .filter_map(|revision| match revision.deployment {
            SccpDeploymentV1::Solana(deployment) => Some(SolanaDeploymentRefV1 {
                program: deployment.program,
                route: deployment.route,
            }),
            _ => None,
        })
        .collect();
    let light_clients = view.attested_light_clients(world);
    let attesting = light_clients.attesting()?;
    Some(SolanaCommitteeStateV1 {
        context: SolanaStatementContextV1 {
            network_id: attesting.network_id,
            instance: attesting.instance,
            genesis_hash,
        },
        generation: attesting.committee.generation,
        keys: attesting.committee.keys.to_vec(),
        deployments,
    })
}

/// The committee's attestation for the public.
async fn attest(
    app: &SharedAppState,
    request: SolanaAttestationRequestV1,
) -> Result<SolanaAttestedV1, SolanaCollectError> {
    let attestor = app
        .solana_attestor
        .as_ref()
        .ok_or(SolanaCollectError::NoEndpoint)?;
    let state = committee_state(&app.state).ok_or(SolanaCollectError::Inactive)?;
    attestor.attest(SolanaAskerV1::Public, state, request).await
}

/// `POST /v1/sccp/solana/attestations`: have the committee sign a Solana record or clock.
///
/// # Errors
/// Refused access or an exceeded rate limit.
pub async fn handler_attestations(
    State(app): State<SharedAppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    NoritoJson(request): NoritoJson<SolanaAttestationRequestV1>,
) -> Result<Response, Error> {
    let route = SOLANA_ATTESTATIONS.path();
    let principal = crate::validate_api_token(&app, &headers)?.authenticated_principal();
    let key = crate::rate_limit_key(&headers, Some(remote.ip()), route, principal);
    // Each request can cost every member calls to its endpoints.
    crate::rate_limit_requests_with_cost(&app, &key, crate::FINALITY_HEAVY_QUERY_RATE_COST).await?;
    let mut response = match attest(&app, request).await {
        Ok(answer) => {
            crate::utils::respond_with_format(&answer, crate::utils::current_response_format())
        }
        Err(refused) => {
            let (status, code) = refusal(&refused);
            super::super::error(status, code, refused.to_string())
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

/// The status and code of a refusal. Only a 503 can turn into an answer without a change of the
/// request or of Solana.
fn refusal(error: &SolanaCollectError) -> (StatusCode, &'static str) {
    match error {
        SolanaCollectError::Inactive | SolanaCollectError::Own(SolanaMemberError::NoDeployment) => {
            (StatusCode::NOT_FOUND, "sccp_not_found")
        }
        SolanaCollectError::Own(SolanaMemberError::BadClock) => {
            (StatusCode::BAD_REQUEST, "sccp_invalid_query")
        }
        SolanaCollectError::Own(
            SolanaMemberError::Refused(_)
            | SolanaMemberError::NotYet { .. }
            | SolanaMemberError::TooOld { .. },
        ) => (StatusCode::CONFLICT, "sccp_solana_refused"),
        SolanaCollectError::Own(_)
        | SolanaCollectError::TooFew { .. }
        | SolanaCollectError::NoEndpoint
        | SolanaCollectError::Internal => {
            (StatusCode::SERVICE_UNAVAILABLE, "sccp_solana_unavailable")
        }
    }
}

#[cfg(feature = "connect")]
pub(crate) use peers::{admit_peer, answer_peer, connect};

/// Shares travel as peer requests, so a member learns who asks from the transport.
#[cfg(feature = "connect")]
mod peers {
    use std::{sync::Weak, time::Instant};

    use iroha_core::torii_proxy::ToriiProxyRequestKindV1;
    use iroha_crypto::{Algorithm, PublicKey};
    use iroha_model_base::peer::PeerId;
    use iroha_sccp::solana::request::SolanaShareV1;
    use tokio::sync::OwnedSemaphorePermit;

    use super::*;
    use crate::{
        AppState, IncomingProxyRefusal, execute_torii_proxy_request_via_peer,
        mark_torii_proxy_request_completed, new_torii_proxy_request, torii_proxy_error_response,
        torii_proxy_now_unix_ms,
    };

    /// Let the node's attestor ask the other members over the peer network of `app`.
    pub(crate) fn connect(app: &SharedAppState) {
        let Some(attestor) = app.solana_attestor.as_ref() else {
            return;
        };
        // The attestor belongs to `app`, so it must not keep it alive.
        let app = Arc::downgrade(app);
        attestor.connect(Box::new(move |key, request, deadline| {
            let app = Weak::clone(&app);
            Box::pin(async move {
                let app = app
                    .upgrade()
                    .ok_or_else(|| "this node is shutting down".to_owned())?;
                ask_peer(&app, &key, request, deadline).await
            })
        }));
    }

    async fn ask_peer(
        app: &SharedAppState,
        key: &[u8; 48],
        request: SolanaAttestationRequestV1,
        deadline: Instant,
    ) -> Result<SolanaShareV1, String> {
        let key = PublicKey::from_bytes(Algorithm::BlsNormal, key)
            .map_err(|error| format!("a member has no valid key: {error}"))?;
        let mut proxied =
            new_torii_proxy_request(app, ToriiProxyRequestKindV1::SolanaShare(request))
                .map_err(|_| "this node has no peer identity".to_owned())?;
        // The member must stop before this node does, or its answer has no reader.
        let remaining = deadline.saturating_duration_since(Instant::now());
        proxied.deadline_unix_ms = torii_proxy_now_unix_ms()?
            .saturating_add(u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX))
            .min(proxied.deadline_unix_ms);
        let request_id = proxied.request_id;
        let outcome =
            execute_torii_proxy_request_via_peer(app, PeerId::new(key), Arc::new(proxied)).await;
        mark_torii_proxy_request_completed(app, request_id).await;
        let answer = outcome.map_err(|error| error.to_string())?;
        if answer.status_code != StatusCode::OK.as_u16() {
            return Err(format!("a member answered {}", answer.status_code));
        }
        norito::decode_canonical(&answer.body)
            .map_err(|error| format!("a member's share does not decode: {error}"))
    }

    /// As whom the registered node `peer` asks: a member of the current committee for itself, and
    /// every other node as one of the others.
    fn asker(state: &ChainState, peer: &PeerId) -> SolanaAskerV1 {
        let world = state.world_view();
        let current =
            store::committee_generations::get(&world, store::committee_current::get(&world));
        let (algorithm, key) = peer.public_key().to_bytes();
        <[u8; 48]>::try_from(key)
            .ok()
            .filter(|key| {
                algorithm == Algorithm::BlsNormal
                    && current.is_some_and(|current| current.keys.contains(key))
            })
            .map_or(SolanaAskerV1::Peer, SolanaAskerV1::Member)
    }

    /// Take a place for a request of the registered node `peer`, or refuse it while that node has
    /// as many as it may. A node that attests nothing answers at once and has no places.
    pub(crate) fn admit_peer(
        app: &AppState,
        peer: &PeerId,
    ) -> Result<Option<OwnedSemaphorePermit>, IncomingProxyRefusal> {
        let Some(attestor) = app.solana_attestor.as_ref() else {
            return Ok(None);
        };
        let place = attestor.place(asker(&app.state, peer));
        place.map(Some).ok_or(IncomingProxyRefusal::Capacity)
    }

    /// Answer the registered node `peer`, which has a place from [`admit_peer`], with this node's
    /// own share.
    pub(crate) async fn answer_peer(
        app: &SharedAppState,
        peer: &PeerId,
        request: SolanaAttestationRequestV1,
    ) -> Response {
        let share = match (app.solana_attestor.as_ref(), committee_state(&app.state)) {
            (Some(attestor), Some(state)) => {
                let asker = asker(&app.state, peer);
                attestor.share(asker, Arc::new(state), request).await
            }
            (None, _) => Err(SolanaCollectError::NoEndpoint),
            (_, None) => Err(SolanaCollectError::Inactive),
        };
        match share.map(|share| norito::encode_canonical(&share)) {
            Ok(Ok(body)) => Response::new(body.into()),
            Ok(Err(_)) => {
                let (status, code) = refusal(&SolanaCollectError::Internal);
                torii_proxy_error_response(status, code, "the share does not encode")
            }
            Err(refused) => {
                let (status, code) = refusal(&refused);
                torii_proxy_error_response(status, code, refused.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
    use iroha_sccp::solana::statement::SolanaRefusal;

    use super::*;

    #[test]
    fn a_refusal_says_whether_asking_again_can_help() {
        let own = SolanaCollectError::Own;
        let later = [
            SolanaCollectError::NoEndpoint,
            SolanaCollectError::Internal,
            SolanaCollectError::TooFew {
                signed: 1,
                needed: 3,
            },
            own(SolanaMemberError::Busy),
            own(SolanaMemberError::Unread("no answer".to_owned())),
        ];
        for error in later {
            assert_eq!(refusal(&error).0, StatusCode::SERVICE_UNAVAILABLE);
        }
        for (error, status) in [
            (SolanaCollectError::Inactive, StatusCode::NOT_FOUND),
            (own(SolanaMemberError::NoDeployment), StatusCode::NOT_FOUND),
            (own(SolanaMemberError::BadClock), StatusCode::BAD_REQUEST),
            (
                own(SolanaMemberError::Refused(SolanaRefusal::OtherOwner)),
                StatusCode::CONFLICT,
            ),
            (
                own(SolanaMemberError::NotYet { finalized: 1 }),
                StatusCode::CONFLICT,
            ),
        ] {
            assert_eq!(refusal(&error).0, status, "{error}");
        }
    }

    #[test]
    fn a_state_without_solana_has_no_committee_for_it() {
        let state = ChainState::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        assert_eq!(committee_state(&state), None);
    }
}
