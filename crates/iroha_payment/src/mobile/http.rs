//! Single-dispatch HTTP transport for one explicitly configured payment account.

use std::{fmt, sync::Arc, time::Duration};

use bytes::Bytes;
use eyre::{Result, WrapErr as _, ensure, eyre};
use http::{HeaderValue, Method, Response, StatusCode, header};
use iroha_service_model::sorafs;
use iroha_torii_shared::route_catalog::runtime_governance::NODE_CAPABILITIES;
use sorafs_manifest::alias_cache::AliasCachePolicy;
use tokio::sync::OnceCell;
use url::Url;
use zeroize::Zeroizing;

pub(super) use crate::compatibility::Incompatible;
use crate::{
    DEFAULT_TORII_REQUEST_TIMEOUT,
    compatibility::{
        CompatibilityRequirement, DataModelCompatibility, NODE_CAPABILITIES_RESPONSE_MAX_BYTES,
        decode_capabilities_body, evaluate_node_compatibility,
    },
    media::{APPLICATION_JSON, enforce_alias_policy},
};

const API_TOKEN: &str = "x-api-token";

// The standalone JNI bridge has no Android application context or Java
// verifier classes. Supply trusted roots to rustls directly on that target.
#[cfg(any(target_os = "android", test))]
fn android_roots() -> reqwest::Result<Vec<reqwest::Certificate>> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .map(|root| reqwest::Certificate::from_der(root.as_ref()))
        .collect()
}

struct Endpoint {
    base: Url,
    token: Option<HeaderValue>,
    client: reqwest::Client,
    compatibility: OnceCell<DataModelCompatibility>,
}

/// Clones share the same validated endpoint, connection pool and capability result.
#[derive(Clone)]
pub(super) struct PaymentHttp(Arc<Endpoint>);

impl fmt::Debug for PaymentHttp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaymentHttp")
            .field("has_api_token", &self.0.token.is_some())
            .finish_non_exhaustive()
    }
}

impl PaymentHttp {
    pub(super) fn new(mut url: Url, api_token: Option<Zeroizing<String>>) -> Result<Self> {
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "invalid Torii endpoint"
        );
        // A provider can name its directory or its versioned API root. Joining
        // an absolute path would discard that provider's original prefix.
        let versioned = url.path().trim_end_matches('/').ends_with("/v1");
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|()| eyre!("invalid Torii base"))?;
            path.pop_if_empty();
            if !versioned {
                path.push("v1");
            }
            path.push("");
        }
        let token = api_token
            .map(|token| {
                ensure!(
                    !token.is_empty() && token.len() <= 65_536 && token.trim() == token.as_str(),
                    "invalid Torii API token"
                );
                // Header clones retain this same zeroizing allocation through the last request.
                let mut value = HeaderValue::from_maybe_shared(Bytes::from_owner(token))
                    .wrap_err("invalid Torii API token")?;
                value.set_sensitive(true);
                Ok::<_, eyre::Report>(value)
            })
            .transpose()?;
        let builder = reqwest::Client::builder().tls_backend_rustls();
        #[cfg(target_os = "android")]
        let builder = builder.tls_certs_only(android_roots()?);
        let client = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(DEFAULT_TORII_REQUEST_TIMEOUT)
            .build()?;
        Ok(Self(Arc::new(Endpoint {
            base: url,
            client,
            token,
            compatibility: OnceCell::new(),
        })))
    }

    /// A compatible model suffices for reads. Only a submission needs the exact schema.
    pub(super) async fn ensure_compatible(&self, submission: bool) -> Result<()> {
        // Cache completed decisions, including hard mismatches. An inconclusive
        // HTTP/codec failure leaves a later call free to run its own probe.
        let decision = self
            .0
            .compatibility
            .get_or_try_init(|| async {
                let request = self
                    .request(Method::GET, NODE_CAPABILITIES.path())?
                    .header(header::ACCEPT, APPLICATION_JSON)
                    .build()?;
                let response = self
                    .send(request, NODE_CAPABILITIES_RESPONSE_MAX_BYTES)
                    .await?;
                ensure!(
                    response.status() == StatusCode::OK,
                    "node capabilities request failed"
                );
                let capabilities = decode_capabilities_body(&response)?;
                Ok::<_, eyre::Report>(evaluate_node_compatibility(&capabilities))
            })
            .await?;
        let requirement = if submission {
            CompatibilityRequirement::Submission
        } else {
            CompatibilityRequirement::DataModel
        };
        decision
            .check(requirement)
            .ok_or_else(|| eyre!("capability probe produced no decision"))?
            .map_err(eyre::Report::new)
    }

    pub(super) fn request(&self, method: Method, route: &str) -> Result<reqwest::RequestBuilder> {
        let relative = route
            .strip_prefix("/v1/")
            .ok_or_else(|| eyre!("invalid Torii route"))?;
        let path = relative.split_once('?').map_or(relative, |(path, _)| path);
        ensure!(
            !relative.contains('#')
                && !relative.bytes().any(|b| b.is_ascii_control())
                && path.split('/').all(|part| !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))),
            "invalid Torii route"
        );
        let url = self.0.base.join(relative)?;
        let mut builder = self
            .0
            .client
            .request(method, url)
            .timeout(DEFAULT_TORII_REQUEST_TIMEOUT);
        if let Some(token) = &self.0.token {
            builder = builder.header(API_TOKEN, token.clone());
        }
        Ok(builder)
    }

    pub(super) async fn send(
        &self,
        mut request: reqwest::Request,
        limit: usize,
    ) -> Result<Response<Vec<u8>>> {
        ensure!(limit != 0, "HTTP response byte limit must be positive");
        // A prepared request is mutable. Recheck custody before sending any credentials.
        ensure!(
            request.url().as_str().starts_with(self.0.base.as_str())
                && request.url().fragment().is_none()
                && !request.headers().contains_key(header::HOST)
                && request
                    .headers()
                    .get_all(API_TOKEN)
                    .iter()
                    .eq(self.0.token.iter()),
            "payment request does not belong to the configured endpoint"
        );
        let timeout = request
            .timeout()
            .copied()
            .unwrap_or(DEFAULT_TORII_REQUEST_TIMEOUT)
            .min(DEFAULT_TORII_REQUEST_TIMEOUT);
        ensure!(!timeout.is_zero(), "payment request deadline elapsed");
        *request.timeout_mut() = Some(timeout);
        let response = self
            .0
            .client
            .execute(request)
            .await
            .map_err(reqwest::Error::without_url)?;
        let response = bounded_response(response, limit).await?;
        enforce_alias_policy(&response, &default_alias_policy())?;
        Ok(response)
    }
}

async fn bounded_response(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Response<Vec<u8>>> {
    let oversized = |actual| crate::Error::ResponseTooLarge {
        maximum: limit,
        actual,
    };
    if let Some(length) = response.content_length()
        && length > u64::try_from(limit).unwrap_or(u64::MAX)
    {
        return Err(oversized(usize::try_from(length).ok()).into());
    }
    // Never reserve from a remote length hint. Check every arriving chunk
    // before growing, including chunked transfers with no Content-Length.
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        let length = body.len().checked_add(chunk.len());
        if length.is_none_or(|n| n > limit) {
            return Err(oversized(length).into());
        }
        if chunk.len() > body.capacity() - body.len() {
            let desired = body.capacity().saturating_mul(2).min(limit);
            body.try_reserve_exact(desired.saturating_sub(body.len()).max(chunk.len()))?;
        }
        body.extend_from_slice(&chunk);
    }
    let mut result = Response::new(body);
    *result.status_mut() = response.status();
    *result.version_mut() = response.version();
    // Preserve all occurrences. The consumer must be able to reject ambiguous headers.
    *result.headers_mut() = std::mem::take(response.headers_mut());
    Ok(result)
}

fn default_alias_policy() -> AliasCachePolicy {
    AliasCachePolicy::new(
        Duration::from_secs(sorafs::DEFAULT_ALIAS_POSITIVE_TTL_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_REFRESH_WINDOW_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_HARD_EXPIRY_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_NEGATIVE_TTL_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_REVOCATION_TTL_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_ROTATION_MAX_AGE_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_SUCCESSOR_GRACE_SECS),
        Duration::from_secs(sorafs::DEFAULT_ALIAS_GOVERNANCE_GRACE_SECS),
    )
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::{compatible_capabilities_body, serve};
