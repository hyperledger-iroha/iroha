//! Binary priced settlement transport. Each call signs exactly one request.

use super::*;
use iroha_torii_shared::private_swap::{PRICED_RESPONSE_MAX_BYTES_V1, PrivateSwapRequestV1};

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
    pub fn private_swap_request_v1<R: PrivateSwapRequestV1>(
        &self,
        endpoint: &Url,
        request: &R,
    ) -> Result<R::Response> {
        validate_private_settlement_endpoint_v1(endpoint)?;
        let body = norito::encode_canonical(request)
            .map_err(|_| eyre!("priced settlement request encoding failed"))?;
        if body.len() > R::ROUTE.request_limit() {
            return Err(eyre!("priced settlement request exceeds its route limit"));
        }
        let url = join_torii_url(endpoint, R::ROUTE.path());
        let request = self
            .account_signed_request(HttpMethod::POST, url, body)?
            .header("Content-Type", APPLICATION_NORITO)
            .header("Accept", APPLICATION_NORITO)
            .max_response_bytes(PRICED_RESPONSE_MAX_BYTES_V1);
        let response = self.send_builder(request)?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "priced settlement request failed with HTTP {}",
                response.status()
            ));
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
            assert!(result.is_err());
            assert_eq!(sent.len(), 1);
        }
    }
}
