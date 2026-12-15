//! Authenticated, node-local priced settlement. The sponsor supplies one
//! committee's payment and their common APX1 evidence. The node's own phase
//! signer verifies and persists these objects. Torii never receives note
//! openings, liquidity reserves or auditor secrets.
//!
//! A height from the client cannot select State. Queries observe exactly one
//! local committed cut. Their responses need independent finality checks.
//! Every operation uses canonical account authentication and the same bounded
//! blocking pools, sidecar store and retention worker as ordinary settlement.

use super::*;
use crate::{RouterBuilder, catalog_post};
use axum::{
    body::Bytes,
    http::{Method, Uri, header},
};
use iroha_core::{
    private_swap::transport::{
        PricedBundleQueryV1, PricedBundleViewV1, PricedCommitV1, PricedPoolQueryV1,
        PricedPoolViewV1, PricedPrepareV1, PricedUploadV1, priced_request_selected_v1,
    },
    state::StateView,
};
use iroha_data_model::nexus::{
    PricedBundleIdV1, PricedBundleStateV1, PrivateSettlementBundleIdMaterialV1,
};
use iroha_torii_shared::private_swap::{
    PRICED_RESPONSE_MAX_BYTES_V1, PrivateSwapRequestV1, PrivateSwapRouteV1,
};

/// Register each canonical type under its own route and body ceiling.
pub(crate) fn mount(builder: &mut RouterBuilder, runtime: &PrivateSettlementToriiRuntimeV1) {
    use iroha_torii_shared::route_catalog::private_settlement as routes;
    let app_state = builder.state().clone();
    macro_rules! priced_post {
        ($route:ident,$request:ty) => {
            builder.route(
                &routes::$route,
                catalog_post(handler::<$request>)
                    .layer(axum::Extension(runtime.clone()))
                    .authenticated_canonical_account_body(
                        app_state.clone(),
                        <$request>::ROUTE.request_limit(),
                    ),
            );
        };
    }
    priced_post!(PRICED_AVAILABILITY_SHARE, PricedUploadV1);
    priced_post!(PRICED_PREPARE_VOTE, PricedPrepareV1);
    priced_post!(PRICED_COMMIT_VOTE, PricedCommitV1);
    priced_post!(PRICED_POOL, PricedPoolQueryV1);
    priced_post!(PRICED_BUNDLE, PricedBundleQueryV1);
}

fn unavailable() -> Response {
    error_response(StatusCode::SERVICE_UNAVAILABLE, "private_swap_unavailable")
}

fn invalid() -> Response {
    error_response(StatusCode::BAD_REQUEST, "private_swap_invalid_request")
}

#[expect(
    clippy::result_large_err,
    reason = "Preserve the HTTP refusal at this transport boundary."
)]
fn check_headers(
    route: PrivateSwapRouteV1,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<(), Response> {
    if method != Method::POST
        || uri.path() != route.path()
        || uri.query().is_some()
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(invalid());
    }
    crate::utils::norito_request_content_type(headers)?;
    if headers.get_all(header::ACCEPT).iter().count() > 1 {
        return Err(invalid());
    }
    crate::utils::ensure_typed_response_format_acceptable(
        headers.get(header::ACCEPT),
        crate::utils::ResponseFormat::Norito,
    )
}

/// Reject duplicate selectors, the wrong schema, trailing data and noncanonical
/// layouts before any sidecar access. The decoder applies aggregate element and
/// allocation ceilings in addition to the route's complete-frame byte ceiling.
#[expect(
    clippy::result_large_err,
    reason = "Preserve the HTTP refusal at this transport boundary."
)]
fn decode_request<R: Operation>(bytes: &[u8]) -> Result<Box<R>, Response> {
    if bytes.is_empty() || bytes.len() > R::ROUTE.request_limit() {
        return Err(invalid());
    }
    let limits = norito::canonical_decode_limits(bytes.len());
    norito::decode_canonical_for_admission_into(bytes, limits, Box::new).map_err(|e| {
        if e.kind() == norito::core::DecodeAttemptErrorKind::Invalid {
            invalid()
        } else {
            PrivateSettlementSheddingV1::Overloaded.response()
        }
    })
}

#[expect(
    clippy::result_large_err,
    reason = "Preserve the HTTP refusal at this transport boundary."
)]
fn response<T: norito::core::NoritoSerialize>(value: &T) -> Result<Response, Response> {
    let len = norito::canonical_frame_len(value).map_err(|_| unavailable())?;
    if len > PRICED_RESPONSE_MAX_BYTES_V1 {
        return Err(unavailable());
    }
    let bytes = norito::encode_canonical(value).map_err(|_| unavailable())?;
    if bytes.len() != len {
        return Err(unavailable());
    }
    Ok((
        [
            (header::CONTENT_TYPE, crate::utils::NORITO_MIME_TYPE),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}

/// Every priced endpoint is a signed POST to a fixed catalog target. Do not
/// select a signer or let an untrusted body choose a request type.
async fn handler<R: Operation>(
    State(app): State<SharedAppState>,
    Extension(runtime): Extension<PrivateSettlementToriiRuntimeV1>,
    Extension(verified): Extension<VerifiedCanonicalRequest>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    check_headers(R::ROUTE, &method, &uri, &headers)?;
    let principal = PrivateSettlementPrincipalV1::Account(&verified.account);
    let worker = runtime.clone();
    let account = verified.account.clone();
    runtime
        .run_blocking(principal, move || {
            let request = decode_request::<R>(&body)?;
            drop(body);
            let view = app.state.view();
            let height = view_height_v1(&view)?;
            if !priced_request_selected_v1(view.world().runtime_selection(), R::ROUTE, height) {
                return Err(unavailable());
            }
            response(&request.execute(&app, view, height, &worker, &account)?)
        })
        .await
}

trait Operation:
    PrivateSwapRequestV1 + for<'de> norito::core::NoritoDeserialize<'de> + Sized + Send + 'static
{
    /// Dispatch only from the admitted worker holding the original account permit.
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the HTTP refusal at this transport boundary."
    )]
    fn execute(
        self,
        app: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        runtime: &PrivateSettlementToriiRuntimeV1,
        account: &AccountId,
    ) -> Result<Self::Response, Response>;
}

#[expect(
    clippy::result_large_err,
    reason = "Preserve the HTTP refusal at this transport boundary."
)]
fn new_work(
    view: &StateView<'_>,
    height: u64,
    account: &AccountId,
    material: &PrivateSettlementBundleIdMaterialV1,
) -> Result<(), Response> {
    if material.sponsor() != account {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "private_settlement_sponsor_required",
        ));
    }
    // Registration needs one block, and a Commit must still be possible in the next.
    if &material.network_id != view.network_id()
        || !private_settlement_prepare_registration_height_is_live_v1(
            height,
            material.authority_context_height,
            material.expiry_height,
        )
    {
        return Err(invalid());
    }
    private_settlement_admission_open_at_view_v1(height, view)?;
    Ok(())
}

impl Operation for PricedUploadV1 {
    fn execute(
        self,
        app: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        runtime: &PrivateSettlementToriiRuntimeV1,
        account: &AccountId,
    ) -> Result<Self::Response, Response> {
        new_work(&view, height, account, &self.intent.material)?;
        // The signer acquires its own view before verification and again
        // before persistence. Both must match this original authorized cut.
        drop(view);
        let store = runtime.store()?;
        runtime
            .phase_signer()?
            .priced_availability_share(&app.state, &store, &self.as_request(), height)
            .map_err(map_prepare_vote_error)
    }
}

impl Operation for PricedPrepareV1 {
    fn execute(
        self,
        _: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        runtime: &PrivateSettlementToriiRuntimeV1,
        account: &AccountId,
    ) -> Result<Self::Response, Response> {
        new_work(
            &view,
            height,
            account,
            &self.request.manifest.intent.material,
        )?;
        let store = runtime.store()?;
        runtime
            .phase_signer()?
            .priced_prepare_vote(&view, &store, &self.request, &self.evidence, height)
            .map_err(map_prepare_vote_error)
    }
}

/// Do not disclose whether an account other than the sponsor has this bundle.
fn sponsored<'a>(
    view: &'a StateView<'_>,
    id: &PricedBundleIdV1,
    account: &AccountId,
) -> Option<&'a PricedBundleStateV1> {
    view.world()
        .priced_settlement_bundles()
        .get(id)
        .filter(|row| {
            let intent = &row.barrier().manifest.intent;
            intent.bundle_id == *id
                && intent.material.sponsor() == account
                && &intent.material.network_id == view.network_id()
        })
}

impl Operation for PricedCommitV1 {
    fn execute(
        self,
        _: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        runtime: &PrivateSettlementToriiRuntimeV1,
        account: &AccountId,
    ) -> Result<Self::Response, Response> {
        // This completes a live obligation. New admission policy cannot
        // erase the registered barrier's pinned authorities or deadlines.
        let bundle = sponsored(&view, &self.bundle_id, account).ok_or_else(unavailable)?;
        if height >= bundle.barrier().manifest.intent.material.expiry_height {
            return Err(invalid());
        }
        let store = runtime.store()?;
        runtime
            .phase_signer()?
            .priced_commit_vote(&view, &store, self.bundle_id, self.leg_ordinal, height)
            .map_err(map_phase_error)
    }
}

impl Operation for PricedPoolQueryV1 {
    fn execute(
        self,
        _: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        _: &PrivateSettlementToriiRuntimeV1,
        _: &AccountId,
    ) -> Result<Self::Response, Response> {
        let pool = view
            .world()
            .private_swap_pools()
            .get(&self.pool_id)
            .ok_or_else(unavailable)?;
        if pool.config.pool_id != self.pool_id || pool.validate(view.network_id()).is_err() {
            return Err(unavailable());
        }
        Ok(PricedPoolViewV1 {
            height,
            pool: pool.clone(),
        })
    }
}

impl Operation for PricedBundleQueryV1 {
    fn execute(
        self,
        _: &SharedAppState,
        view: StateView<'_>,
        height: u64,
        _: &PrivateSettlementToriiRuntimeV1,
        account: &AccountId,
    ) -> Result<Self::Response, Response> {
        let bundle = sponsored(&view, &self.bundle_id, account).ok_or_else(unavailable)?;
        match bundle {
            PricedBundleStateV1::Registered(row) => row.validate_shape(),
            PricedBundleStateV1::Completed(row) => row.validate_shape(),
            PricedBundleStateV1::Released(row) => row.validate_shape(),
        }
        .map_err(|_| unavailable())?;
        Ok(PricedBundleViewV1 {
            height,
            bundle: bundle.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tests_runtime_handlers as fixtures, utils::NORITO_MIME_TYPE};
    use axum::{body::Body, http::Request};
    use iroha_data_model::nexus::SwapPoolIdV1;
    use iroha_torii_shared::route_catalog::{EnabledFeatures, RouteCatalog, private_settlement};
    use tower::ServiceExt as _;

    fn pool_selector() -> PricedPoolQueryV1 {
        PricedPoolQueryV1 {
            pool_id: SwapPoolIdV1::new([7; 32]),
        }
    }

    #[tokio::test]
    async fn frames_are_exact_bounded_typed_and_private() {
        let query = pool_selector();
        let mut wire = norito::encode_canonical(&query).unwrap();
        assert_eq!(*decode_request::<PricedPoolQueryV1>(&wire).unwrap(), query);
        assert!(decode_request::<PricedBundleQueryV1>(&wire).is_err());
        assert!(decode_request::<PricedPoolQueryV1>(&[]).is_err());
        let http = response(&query).unwrap();
        assert_eq!(http.status(), StatusCode::OK);
        assert_eq!(http.headers()[header::CONTENT_TYPE], NORITO_MIME_TYPE);
        assert_eq!(http.headers()[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(
            axum::body::to_bytes(http.into_body(), wire.len())
                .await
                .unwrap()
                .as_ref(),
            wire.as_slice()
        );
        wire.push(0);
        assert!(decode_request::<PricedPoolQueryV1>(&wire).is_err());
        wire.resize(PricedPoolQueryV1::ROUTE.request_limit() + 1, 0);
        assert!(decode_request::<PricedPoolQueryV1>(&wire).is_err());
        assert!(response(&vec![0_u8; PRICED_RESPONSE_MAX_BYTES_V1 + 1]).is_err());
    }

    #[test]
    fn signed_target_and_media_cannot_be_reinterpreted() {
        let route = PrivateSwapRouteV1::Prepare;
        let uri = route.path().parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(
            check_headers(route, &Method::POST, &uri, &headers)
                .unwrap_err()
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        headers.insert(header::CONTENT_TYPE, NORITO_MIME_TYPE.parse().unwrap());
        headers.insert(header::ACCEPT, NORITO_MIME_TYPE.parse().unwrap());
        check_headers(route, &Method::POST, &uri, &headers).unwrap();
        assert!(check_headers(route, &Method::GET, &uri, &headers).is_err());
        assert!(check_headers(PrivateSwapRouteV1::Commit, &Method::POST, &uri, &headers).is_err());
        let query = format!("{}?height=1", route.path()).parse().unwrap();
        assert!(check_headers(route, &Method::POST, &query, &headers).is_err());
        for (header, value, status) in [
            (header::ACCEPT, NORITO_MIME_TYPE, StatusCode::BAD_REQUEST),
            (
                header::CONTENT_TYPE,
                NORITO_MIME_TYPE,
                StatusCode::BAD_REQUEST,
            ),
            (header::CONTENT_ENCODING, "gzip", StatusCode::BAD_REQUEST),
        ] {
            let mut duplicate = headers.clone();
            duplicate.append(header, value.parse().unwrap());
            assert_eq!(
                check_headers(route, &Method::POST, &uri, &duplicate)
                    .unwrap_err()
                    .status(),
                status
            );
        }
        headers.insert(header::ACCEPT, "application/json".parse().unwrap());
        assert_eq!(
            check_headers(route, &Method::POST, &uri, &headers)
                .unwrap_err()
                .status(),
            StatusCode::NOT_ACCEPTABLE
        );
    }

    #[tokio::test]
    async fn only_the_sponsor_can_request_live_work_on_this_network() {
        let app = fixtures::mk_app_state_for_tests();
        let view = app.state.view();
        let sponsor = fixtures::checked_torii_test_account_id(0x45, "sponsor");
        let stranger = fixtures::checked_torii_test_account_id(0x46, "different account");
        let (manifest, _) = iroha_test_samples::private_settlement::finalization_manifest_v1(
            view.network_id(),
            &sponsor,
        );
        let mut material = manifest.proof_intent().material;
        let start = material.authority_context_height;
        assert_eq!(
            new_work(&view, start, &stranger, &material)
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        for height in [
            start - 1,
            material.expiry_height - 1,
            material.expiry_height,
            u64::MAX,
        ] {
            assert_eq!(
                new_work(&view, height, &sponsor, &material)
                    .unwrap_err()
                    .status(),
                StatusCode::BAD_REQUEST
            );
        }
        material.network_id = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"unrelated priced chain")),
        );
        assert_eq!(
            new_work(&view, start, &sponsor, &material)
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn mounted_routes_enforce_body_signatures_quota_and_committed_activation() {
        let _guard =
            fixtures::app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let key = fixtures::checked_torii_test_ed25519_keypair(0x39, "derive priced route sponsor");
        let account = AccountId::new(key.public_key().clone());
        let app =
            fixtures::mk_app_state_for_tests_with_world(fixtures::world_with_account(&account));
        let mut builder = RouterBuilder::new(
            app.clone(),
            RouteCatalog::new(private_settlement::PRICED_ROUTES),
            EnabledFeatures::new(&["app_api"]),
        )
        .unwrap();
        let runtime = PrivateSettlementToriiRuntimeV1 {
            store: None,
            availability_signer: None,
            phase_signer: None,
            admission: PrivateSettlementRequestAdmissionV1::new(
                &iroha_config::parameters::actual::NexusAtomicPrivateSettlement {
                    max_inflight_requests: std::num::NonZeroU32::new(2).unwrap(),
                    max_inflight_requests_per_account: std::num::NonZeroU32::new(1).unwrap(),
                    ..Default::default()
                },
            ),
        };
        mount(&mut builder, &runtime);
        let router = builder.finish().unwrap().0.with_state(app.clone());
        let post = |path: &str, body: Vec<u8>, sign: bool| {
            let uri: Uri = path.parse().unwrap();
            let mut request = Request::builder()
                .method(Method::POST)
                .uri(uri.clone())
                .header(header::CONTENT_TYPE, NORITO_MIME_TYPE)
                .header(header::ACCEPT, NORITO_MIME_TYPE)
                .body(Body::from(body.clone()))
                .unwrap();
            if sign {
                request.headers_mut().extend(fixtures::signed_app_headers(
                    &account,
                    &key,
                    &Method::POST,
                    &uri,
                    &body,
                ));
            }
            router.clone().oneshot(request)
        };
        let wire = norito::encode_canonical(&pool_selector()).unwrap();
        for descriptor in private_settlement::PRICED_ROUTES {
            assert_eq!(
                post(descriptor.path(), wire.clone(), false)
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            let expected = if descriptor.path() == PricedPoolQueryV1::ROUTE.path() {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::BAD_REQUEST
            };
            assert_eq!(
                post(descriptor.path(), wire.clone(), true)
                    .await
                    .unwrap()
                    .status(),
                expected
            );
        }
        let path = PricedPoolQueryV1::ROUTE.path();
        let oversized = vec![0_u8; PricedPoolQueryV1::ROUTE.request_limit() + 1];
        assert_eq!(
            post(path, oversized, true).await.unwrap().status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let lease = runtime
            .admission
            .admit(PrivateSettlementPrincipalV1::Account(&account))
            .unwrap();
        let busy = post(path, wire.clone(), true).await.unwrap();
        assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(busy.headers()[header::RETRY_AFTER], "1");
        drop(lease);
        assert_eq!(
            post(path, wire, true).await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let view = app.state.view();
        let bundle_id = PricedBundleIdV1(Hash::new(b"unregistered priced leg"));
        assert!(sponsored(&view, &bundle_id, &account).is_none());
        assert_eq!(
            PricedCommitV1 {
                bundle_id,
                leg_ordinal: 0
            }
            .execute(&app, view, 0, &runtime, &account)
            .unwrap_err()
            .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
