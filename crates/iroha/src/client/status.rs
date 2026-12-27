//! Public asynchronous node diagnostics on one immutable client context.

use super::{Client, WireFormatPreference, dispatch, join_torii_url};
use crate::{
    Error, Result, StatusFailureReason,
    http::{Method, Response, StatusCode},
};
use iroha_torii_shared::{route_catalog, status::Status as NodeStatus};

pub(super) const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
// One fixed-field block header, including framing or pretty-printed JSON.
pub(super) const MAX_TIP_BYTES: usize = 16 * 1024;
const MAX_VERSION_BYTES: usize = 16 * 1024;
const GET: &str = "diagnostic.status";
const VERSION: &str = "core.api_version";

/// Public node status, latest ledger height and protocol-version reads.
#[derive(Clone, Copy, Debug)]
pub struct Status<'a> {
    client: &'a Client,
}

impl Client {
    /// Access public node diagnostics through the context's asynchronous transport.
    #[must_use]
    pub const fn status(&self) -> Status<'_> {
        Status { client: self }
    }
}

impl Status<'_> {
    /// Read one negotiated node status document.
    ///
    /// # Errors
    /// Returns structured transport, deadline, response-bound, HTTP or decode errors.
    pub async fn get(&self) -> Result<NodeStatus> {
        let response = dispatch::send(
            self.client,
            GET,
            self.client
                .default_request(
                    Method::GET,
                    join_torii_url(
                        &self.client.torii_url,
                        route_catalog::diagnostic::STATUS.path(),
                    ),
                )
                .max_response_bytes(MAX_RESPONSE_BYTES),
            self.client.wire_format_preference.accept_header(),
        )
        .await?;
        decode_response(response, self.client.wire_format_preference)
    }

    /// Read the newest ledger header's height without requiring node telemetry.
    ///
    /// This is an untrusted scan bound. Verify the block and its execution
    /// against independently pinned finality before relying on its contents.
    ///
    /// # Errors
    /// Returns transport, HTTP or decoding errors, including an empty or ambiguous page.
    pub async fn latest_ledger_height(&self) -> Result<u64> {
        let route = route_catalog::core::LEDGER_HEADERS;
        let mut url = join_torii_url(&self.client.torii_url, route.path());
        url.query_pairs_mut().append_pair("limit", "1");
        let preference = self.client.wire_format_preference;
        let response = dispatch::send(
            self.client,
            route.stable_route_id(),
            self.client
                .default_request(Method::GET, url)
                .max_response_bytes(MAX_TIP_BYTES),
            preference.accept_header(),
        )
        .await?;
        let headers: Vec<iroha_data_model::block::BlockHeader> =
            decode_negotiated(route.stable_route_id(), response, preference)?;
        match headers.as_slice() {
            [header] => Ok(header.height().get()),
            _ => Err(decode_error(
                route.stable_route_id(),
                "expected exactly one ledger header",
            )),
        }
    }

    /// Read the node's active API version from its canonical text endpoint.
    ///
    /// # Errors
    /// Returns structured dispatch errors or rejects an invalid text response.
    pub async fn version(&self) -> Result<String> {
        let response = dispatch::send(
            self.client,
            VERSION,
            self.client
                .default_request(
                    Method::GET,
                    join_torii_url(
                        &self.client.torii_url,
                        route_catalog::core::API_VERSION.path(),
                    ),
                )
                .max_response_bytes(MAX_VERSION_BYTES),
            // Public routes negotiate canonical typed errors before dispatch;
            // the version endpoint's successful representation remains text.
            "text/plain, application/json",
        )
        .await?;
        if response.status() != StatusCode::OK {
            return Err(Error::Http {
                operation: VERSION,
                status: response.status().as_u16(),
                retry_after: crate::error::retry_after(response.headers()),
                body: response.into_body(),
            });
        }
        if !dispatch::media_type(VERSION, &response)?.eq_ignore_ascii_case("text/plain") {
            return Err(decode_error(
                VERSION,
                "expected text/plain version response",
            ));
        }
        let version = std::str::from_utf8(response.body())
            .map_err(|error| decode_error(VERSION, error))?
            .trim();
        if version.is_empty() {
            return Err(decode_error(VERSION, "server version response was empty"));
        }
        Ok(version.to_owned())
    }
}

fn decode_error(operation: &'static str, details: impl std::fmt::Display) -> Error {
    Error::Decode {
        operation,
        details: details.to_string(),
    }
}

pub(super) fn decode_response(
    response: Response<Vec<u8>>,
    preference: WireFormatPreference,
) -> Result<NodeStatus> {
    if response.status() == StatusCode::SERVICE_UNAVAILABLE {
        let mut codes = response.headers().get_all("x-iroha-reject-code").iter();
        let reason = codes
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(StatusFailureReason::from_code);
        let reason = if codes.next().is_none() { reason } else { None };
        return Err(Error::StatusUnavailable {
            reason,
            retry_after: crate::error::retry_after(response.headers()),
        });
    }
    decode_negotiated(GET, response, preference)
}

fn decode_negotiated<T>(
    operation: &'static str,
    response: Response<Vec<u8>>,
    preference: WireFormatPreference,
) -> Result<T>
where
    T: norito::json::JsonDeserialize
        + norito::NoritoSerialize
        + for<'de> norito::NoritoDeserialize<'de>,
{
    if response.status() != StatusCode::OK {
        return Err(Error::Http {
            operation,
            status: response.status().as_u16(),
            retry_after: crate::error::retry_after(response.headers()),
            body: response.into_body(),
        });
    }
    let media_type = dispatch::media_type(operation, &response)?;
    let is_json = media_type.eq_ignore_ascii_case("application/json");
    let is_norito = media_type.eq_ignore_ascii_case("application/x-norito");
    match preference {
        WireFormatPreference::NoritoOnly if !is_norito => {
            return Err(decode_error(operation, "response violates NoritoOnly"));
        }
        WireFormatPreference::JsonOnly if !is_json => {
            return Err(decode_error(operation, "response violates JsonOnly"));
        }
        _ => {}
    }
    if is_json {
        norito::json::from_slice(response.body()).map_err(|error| decode_error(operation, error))
    } else if is_norito {
        norito::decode_from_bytes(response.body()).map_err(|error| {
            let payload = if operation == GET {
                "status"
            } else {
                "ledger headers"
            };
            decode_error(
                operation,
                format!("failed to decode {payload} Norito payload: {error}"),
            )
        })
    } else {
        Err(decode_error(operation, "expected JSON or Norito response"))
    }
}
