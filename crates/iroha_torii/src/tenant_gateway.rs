//! The boundary between Torii's HTTP contract and a hosted application's.
//!
//! Torii negotiates representations, answers CORS preflights and rewrites failures for its own
//! routes. An application behind the Soracloud gateway owns those decisions for its responses,
//! so the outer layers use the rules here to leave them alone.

use std::{
    convert::Infallible,
    task::{Context, Poll},
};

use axum::{
    body::Body,
    http::{Request, Response as HttpResponse},
    response::Response,
};
use futures::future::Either;
use tower::{Layer, Service};
use tower_http::cors::{Cors, CorsLayer};

use crate::{MatchedRouteMetadata, route_catalog::soracloud_gateway};

/// Marks a response that a tenant produced for the exact revision Torii selected.
///
/// Torii sets this only after it has written the served-revision headers. It is an extension, so
/// neither a tenant nor a peer can send it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedTenantResponse;

/// Report whether this route belongs to the public Soracloud gateway.
pub fn is_gateway_route(route: Option<&MatchedRouteMetadata>) -> bool {
    route.is_some_and(|route| {
        [
            &soracloud_gateway::LOCAL_ROOT,
            &soracloud_gateway::LOCAL_PATH,
        ]
        .iter()
        .any(|gateway| gateway.stable_route_id() == route.stable_route_id())
    })
}

/// Report whether a tenant, not Torii, wrote this response.
pub fn is_committed_tenant_response(response: &Response) -> bool {
    response
        .extensions()
        .get::<CommittedTenantResponse>()
        .is_some()
}

/// Applies the operator's CORS policy to every route except the gateway.
///
/// The policy describes Torii's own API. A tenant's preflight must reach the tenant, and its
/// `Access-Control-*` headers must not be replaced.
#[derive(Clone, Debug)]
pub struct OwnRoutesCorsLayer(pub CorsLayer);

/// Service produced by [`OwnRoutesCorsLayer`].
#[derive(Clone, Debug)]
pub struct OwnRoutesCors<S>(Cors<S>);

impl<S> Layer<S> for OwnRoutesCorsLayer {
    type Service = OwnRoutesCors<S>;

    fn layer(&self, inner: S) -> Self::Service {
        OwnRoutesCors(self.0.layer(inner))
    }
}

impl<S> Service<Request<Body>> for OwnRoutesCors<S>
where
    S: Service<Request<Body>, Response = HttpResponse<Body>, Error = Infallible>,
{
    type Response = HttpResponse<Body>;
    type Error = Infallible;
    type Future = Either<S::Future, <Cors<S> as Service<Request<Body>>>::Future>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.0.poll_ready(context)
    }

    fn call(&mut self, request: Request<Body>) -> Self::Future {
        if is_gateway_route(request.extensions().get::<MatchedRouteMetadata>()) {
            Either::Left(self.0.get_mut().call(request))
        } else {
            Either::Right(self.0.call(request))
        }
    }
}
