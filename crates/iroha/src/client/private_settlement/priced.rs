//! Binary priced settlement transport. Every destination gets its own signed POST.

use super::*;
use iroha_torii_shared::private_swap::{PRICED_RESPONSE_MAX_BYTES_V1, PrivateSwapRequestV1};

/// Redacted status of a non-successful priced settlement POST.
///
/// This identifies an HTTP response without exposing the endpoint, signed
/// request or response body. The status alone cannot identify the cause of
/// a uniform phase refusal or establish whether a prior request took effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapHttpError {
    /// HTTP status returned by the endpoint.
    pub status: u16,
    /// True only for HTTP 400 with the recognized uniform phase refusal code.
    /// This distinguishes a refused vote from a malformed request or overload.
    pub phase_rejected: bool,
}

impl std::fmt::Display for PrivateSwapHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "priced settlement request failed with HTTP {}",
            self.status
        )
    }
}

impl std::error::Error for PrivateSwapHttpError {}

// Torii negotiates errors using the same Accept header as a successful vote.
// Only the status and the uniform public code cross this redaction boundary.
// A caller must never mistake a malformed request or overload for a refusal.
fn priced_phase_rejected(response: &Response<Vec<u8>>) -> bool {
    const REFUSAL: &str = "private_settlement_phase_rejected";
    if response.status() != StatusCode::BAD_REQUEST || response.body().len() > 4096 {
        return false;
    }
    let Ok(media) = exact_single_response_header_bytes(response, "content-type") else {
        return false;
    };
    let mut codes = response.headers().get_all("x-iroha-reject-code").iter();
    if codes
        .next()
        .is_some_and(|code| code.as_bytes() != REFUSAL.as_bytes())
        || codes.next().is_some()
    {
        return false;
    }
    let envelope: Option<iroha_torii_shared::ErrorEnvelope> =
        if media == APPLICATION_NORITO.as_bytes() {
            norito::decode_canonical(response.body()).ok()
        } else if Client::is_exact_json_content_type_bytes(media) {
            norito::json::from_slice(response.body()).ok()
        } else {
            None
        };
    envelope.is_some_and(|error| error.code() == REFUSAL)
}

impl Client {
    /// Send a priced private settlement request to one explicit committee endpoint.
    ///
    /// The caller owns endpoint selection, verification of returned signatures
    /// against the committed roster and comparison of observations with certified
    /// ledger state. A successful POST alone provides no finality guarantee.
    /// This call performs no automatic replay of a vote or upload.
    ///
    /// # Errors
    /// Rejects invalid endpoints, oversized messages, signing or transport
    /// failures, non-success statuses and ambiguous or noncanonical responses.
    /// A non-200 response carries a downcastable [`PrivateSwapHttpError`].
    pub fn private_swap_request_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoint: &Url,
        request: &R,
    ) -> Result<R::Response> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = Self::encode_private_swap_v1(request)?;
        self.send_private_swap_v1::<R>(endpoint, body)
    }

    /// Encode one priced operation and send it to exactly four distinct members.
    ///
    /// Supply the endpoints of the receiving committee in authenticated roster
    /// order. The canonical body is shared only within this call. Each POST has
    /// an independent nonce and account signature. No failed POST is replayed.
    /// The roster must belong to the local leg. Never send a different leg's
    /// restricted material to these endpoints.
    /// The caller must check returned signer identities, votes and quorum.
    ///
    /// # Errors
    /// Invalid endpoints or an invalid body prevent dispatch. After dispatch all
    /// started workers are joined. Any failure fails the call, even if the other
    /// members replied successfully. A failure does not undo a member's vote.
    pub fn private_swap_committee_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoints: &[Url],
        request: &R,
    ) -> Result<Vec<R::Response>>
    where
        R::Response: Send,
    {
        validate_private_settlement_committee_endpoints_v1(endpoints)?;
        let body = Self::encode_private_swap_v1(request)?;
        collect_private_settlement_committee_responses_v1(|index| {
            self.send_private_swap_v1::<R>(&endpoints[index], body.clone())
        })?
        .into_iter()
        .enumerate()
        .map(|(index, response)| {
            response.wrap_err_with(|| format!("priced operation {:?} member {index}", R::ROUTE))
        })
        .collect()
    }

    fn encode_private_swap_v1<R: PrivateSwapRequestV1>(request: &R) -> Result<Vec<u8>> {
        let body = norito::encode_canonical(request)
            .map_err(|_| eyre!("priced settlement request encoding failed"))?;
        if body.len() > R::ROUTE.request_limit() {
            return Err(eyre!("priced settlement request exceeds its route limit"));
        }
        Ok(body)
    }

    fn send_private_swap_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoint: &Url,
        body: Vec<u8>,
    ) -> Result<R::Response> {
        let url = join_torii_url(endpoint, R::ROUTE.path());
        let request = self
            .account_signed_request(HttpMethod::POST, url, body)?
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", APPLICATION_NORITO)
            .max_response_bytes(PRICED_RESPONSE_MAX_BYTES_V1);
        let response = self.send_builder(request)?;
        if response.status() != StatusCode::OK {
            return Err(PrivateSwapHttpError {
                status: response.status().as_u16(),
                phase_rejected: priced_phase_rejected(&response),
            }
            .into());
        }
        if response.headers().get_all("Content-Type").iter().count() != 1
            || !Self::is_norito_content_type(Self::response_content_type(&response))
            || response.body().len() > PRICED_RESPONSE_MAX_BYTES_V1
        {
            return Err(eyre!("unexpected priced settlement response envelope"));
        }
        norito::decode_canonical(response.body())
            .map_err(|_| eyre!("invalid canonical priced settlement response"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::evidence_http_tests::{base_url, capture_requests, client_with_base_url};
    use crate::client::tests::assert_canonical_account_signed_request;
    use iroha_torii_shared::private_swap::PrivateSwapRouteV1;

    #[derive(norito::derive::NoritoSerialize, norito::NoritoSchema)]
    #[norito_schema(name = "iroha::client::private_settlement::priced::tests::Selector")]
    struct Selector(Vec<u8>);

    impl PrivateSwapRequestV1 for Selector {
        type Response = u64;
        const ROUTE: PrivateSwapRouteV1 = PrivateSwapRouteV1::Pool;
    }

    #[test]
    fn priced_post_signs_the_exact_canonical_body_and_limits_the_reply() {
        let client = client_with_base_url(base_url());
        let payload = Selector(vec![19; 32]);
        let response = Response::builder()
            .header("content-type", APPLICATION_NORITO)
            .body(norito::encode_canonical(&42_u64).unwrap())
            .unwrap();
        let (result, sent) = capture_requests(response, |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .private_swap_request_v1(&base_url().join("member/").unwrap(), &payload)
        });
        assert_eq!(result.unwrap(), 42);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].url.path(), "/member/v1/nexus/private-swaps/pool");
        assert_eq!(sent[0].body, norito::encode_canonical(&payload).unwrap());
        assert_eq!(sent[0].max_response_bytes, PRICED_RESPONSE_MAX_BYTES_V1);
        assert_canonical_account_signed_request(&client, &sent[0]);
    }

    #[test]
    fn priced_committee_signs_one_canonical_body_independently_for_every_member() {
        let client = client_with_base_url(base_url());
        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        let payload = Selector(vec![21; 32]);
        let expected = norito::encode_canonical(&payload).unwrap();
        let response = Response::builder()
            .header("content-type", APPLICATION_NORITO)
            .body(norito::encode_canonical(&42_u64).unwrap())
            .unwrap();
        let (result, sent) = capture_requests(response, |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .private_swap_committee_v1(&endpoints, &payload)
        });
        assert_eq!(result.unwrap(), vec![42; 4]);
        assert_eq!(sent.len(), 4);
        let mut targets = BTreeSet::new();
        let mut nonces = BTreeSet::new();
        for request in &sent {
            assert!(targets.insert(request.url.clone()));
            assert_eq!(request.body, expected);
            assert_eq!(request.max_response_bytes, PRICED_RESPONSE_MAX_BYTES_V1);
            assert_canonical_account_signed_request(&client, request);
            let nonce = request
                .headers
                .iter()
                .find(|(name, _)| name == HEADER_NONCE)
                .unwrap();
            assert!(nonces.insert(nonce.1.clone()));
        }
        assert_eq!(
            targets,
            endpoints
                .iter()
                .map(|endpoint| { join_torii_url(endpoint, PrivateSwapRouteV1::Pool.path()) })
                .collect::<BTreeSet<_>>()
        );
    }

    #[test]
    fn priced_committee_validates_all_destinations_and_refuses_partial_success() {
        use crate::client::evidence_http_tests::with_mock_http;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let count = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&count);
        let endpoints = (0..4)
            .map(|i| base_url().join(&format!("member{i}/")).unwrap())
            .collect::<Vec<_>>();
        with_mock_http(
            move |snapshot| {
                calls.fetch_add(1, Ordering::Relaxed);
                let i = (0_u64..4)
                    .find(|i| snapshot.url.path().starts_with(&format!("/member{i}/")))
                    .unwrap();
                Ok(Response::builder()
                    .status(if i == 1 { 429 } else { 200 })
                    .header("content-type", APPLICATION_NORITO)
                    .body(norito::encode_canonical(&i).unwrap())
                    .unwrap())
            },
            |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                let payload = Selector(vec![7; 32]);
                let mut duplicate = endpoints.clone();
                duplicate[3] = duplicate[1].clone();
                assert!(
                    client
                        .private_swap_committee_v1(&duplicate, &payload)
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_committee_v1(&endpoints[..3], &payload)
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_committee_v1(&endpoints, &Selector(vec![0; 257]))
                        .is_err()
                );
                assert_eq!(count.load(Ordering::Relaxed), 0);
                let err = client
                    .private_swap_committee_v1(&endpoints, &payload)
                    .unwrap_err();
                assert!(err.to_string().contains("member 1"));
                assert!(format!("{err:#}").contains("HTTP 429"));
                assert_eq!(
                    err.downcast_ref::<PrivateSwapHttpError>(),
                    Some(&PrivateSwapHttpError {
                        status: 429,
                        phase_rejected: false
                    })
                );
                assert_eq!(count.load(Ordering::Relaxed), 4);
            },
        );
    }

    #[test]
    fn priced_refusal_requires_the_uniform_public_code_and_bad_request_status() {
        for (status, code, rejected) in [
            (400, "private_settlement_phase_rejected", true),
            (400, "private_swap_invalid_request", false),
            (400, "bad_request", false),
            (429, "private_settlement_phase_rejected", false),
            (503, "private_settlement_phase_rejected", false),
        ] {
            let envelope = iroha_torii_shared::ErrorEnvelope::new(code, "sensitive detail");
            for (media, bytes) in [
                (APPLICATION_JSON, norito::json::to_vec(&envelope).unwrap()),
                (APPLICATION_NORITO, norito::to_bytes(&envelope).unwrap()),
            ] {
                let response = Response::builder()
                    .status(status)
                    .header("content-type", media)
                    .body(bytes)
                    .unwrap();
                let (result, sent) = capture_requests(response, |transport| {
                    client_with_base_url(base_url())
                        .with_test_http_transport(transport)
                        .private_swap_request_v1(&base_url(), &Selector(vec![7; 32]))
                });
                let err = result.unwrap_err();
                assert_eq!(sent.len(), 1);
                assert!(!format!("{err:?}").contains("sensitive detail"));
                assert_eq!(
                    err.downcast_ref::<PrivateSwapHttpError>(),
                    Some(&PrivateSwapHttpError {
                        status,
                        phase_rejected: rejected
                    }),
                    "unexpected {media} classification"
                );
            }
        }
    }

    #[test]
    fn priced_refusal_needs_an_unambiguous_bounded_envelope() {
        let code = "private_settlement_phase_rejected";
        let envelope = iroha_torii_shared::ErrorEnvelope::new(code, "The request is invalid.");
        let bytes = norito::to_bytes(&envelope).unwrap();
        let reply = || {
            Response::builder()
                .status(400)
                .header("content-type", APPLICATION_NORITO)
        };
        assert!(priced_phase_rejected(&reply().body(bytes.clone()).unwrap()));
        let mut trailing = bytes.clone();
        trailing.push(0);
        for invalid in [
            reply().body(trailing).unwrap(),
            reply().body(bytes[..bytes.len() - 1].to_vec()).unwrap(),
            reply().body(vec![0; 4097]).unwrap(),
            reply()
                .body(norito::json::to_vec(&envelope).unwrap())
                .unwrap(),
            reply()
                .header("content-type", APPLICATION_NORITO)
                .body(bytes.clone())
                .unwrap(),
            reply()
                .header("x-iroha-reject-code", "bad_request")
                .body(bytes.clone())
                .unwrap(),
            reply()
                .header("x-iroha-reject-code", code)
                .header("x-iroha-reject-code", code)
                .body(bytes.clone())
                .unwrap(),
            Response::builder()
                .status(400)
                .header("x-iroha-reject-code", code)
                .body(vec![])
                .unwrap(),
        ] {
            assert!(!priced_phase_rejected(&invalid));
        }
    }

    #[test]
    fn priced_transport_refuses_invalid_inputs_and_never_replays_a_refusal() {
        let valid = norito::encode_canonical(&42_u64).unwrap();
        for (code, kind, extra) in [
            (429, APPLICATION_NORITO, false),
            (200, APPLICATION_JSON, false),
            (200, APPLICATION_NORITO, true),
        ] {
            let mut bytes = valid.clone();
            if extra {
                bytes.push(0);
            }
            let response = Response::builder()
                .status(code)
                .header("content-type", kind)
                .body(bytes)
                .unwrap();
            let (result, sent) = capture_requests(response, |transport| {
                let client = client_with_base_url(base_url()).with_test_http_transport(transport);
                assert!(
                    client
                        .private_swap_request_v1(&base_url(), &Selector(vec![0; 257]))
                        .is_err()
                );
                assert!(
                    client
                        .private_swap_request_v1(&base_url().join("?q").unwrap(), &Selector(vec![]))
                        .is_err()
                );
                client.private_swap_request_v1(&base_url(), &Selector(vec![0; 32]))
            });
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<PrivateSwapHttpError>()
                    .map(|e| e.status),
                (code == 429).then_some(429)
            );
            assert_eq!(sent.len(), 1);
        }
    }
}
