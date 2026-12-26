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
    http::{Method, Request},
    response::Response,
};
use futures::future::{BoxFuture, Either};
use tower::{Layer, Service};
use tower_http::cors::{Cors, CorsLayer};

use crate::{MatchedRouteMetadata, route_catalog::soracloud_gateway};

/// Marks a response that a tenant produced for the exact revision Torii selected.
///
/// Torii sets this only after it has written the served-revision headers. It is an extension, so
/// neither a tenant nor a peer can send it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommittedTenantResponse;

/// Marks a refused `OPTIONS` request that no tenant could have received.
///
/// Torii's own policy answers such a preflight. It must not answer one that a tenant could have
/// received: the tenant may refuse it, and a browser would then send what the tenant refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreflightWithoutTenant;

/// Report whether this route belongs to the public Soracloud gateway.
pub fn is_gateway_route(route: Option<&MatchedRouteMetadata>) -> bool {
    route.is_some_and(|route| {
        soracloud_gateway::ROUTES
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

/// Applies the operator's CORS policy to every response that Torii writes itself.
///
/// On the gateway routes a preflight goes to the tenant, and the `Access-Control-*` headers of its
/// responses are not replaced. Torii's own refusals there still need the policy. Without it a
/// browser hides the status and the reject code from the page.
#[derive(Clone, Debug)]
pub struct OwnResponsesCorsLayer(pub CorsLayer);

/// Service produced by [`OwnResponsesCorsLayer`].
#[derive(Clone, Debug)]
pub struct OwnResponsesCors<S> {
    policy: CorsLayer,
    inner: Cors<S>,
}

impl<S> Layer<S> for OwnResponsesCorsLayer {
    type Service = OwnResponsesCors<S>;

    fn layer(&self, inner: S) -> Self::Service {
        OwnResponsesCors {
            policy: self.0.clone(),
            inner: self.0.layer(inner),
        }
    }
}

impl<S> Service<Request<Body>> for OwnResponsesCors<S>
where
    S: Service<Request<Body>, Response = Response, Error = Infallible>,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Either<
        BoxFuture<'static, Result<Response, Infallible>>,
        <Cors<S> as Service<Request<Body>>>::Future,
    >;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, request: Request<Body>) -> Self::Future {
        if !is_gateway_route(request.extensions().get::<MatchedRouteMetadata>()) {
            return Either::Right(self.inner.call(request));
        }
        let policy = self.policy.clone();
        // The policy reads nothing else of a request.
        let mut described = Request::new(Body::empty());
        *described.headers_mut() = request.headers().clone();
        let answer = self.inner.get_mut().call(request);
        Either::Left(Box::pin(async move {
            let response = answer.await?;
            if is_committed_tenant_response(&response) {
                return Ok(response);
            }
            // The policy replaces the response to `OPTIONS`. To every other method it adds its
            // headers, which is also right for a preflight that failed on its way to a tenant.
            if response
                .extensions()
                .get::<PreflightWithoutTenant>()
                .is_some()
            {
                *described.method_mut() = Method::OPTIONS;
            }
            let mut response = Some(response);
            policy
                .layer(tower::service_fn(move |_: Request<Body>| {
                    std::future::ready(Ok(response.take().expect("the policy is applied once")))
                }))
                .call(described)
                .await
        }))
    }
}
