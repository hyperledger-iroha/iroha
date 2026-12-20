//! Local matched-workload evidence from one instrumented validator's State view.
//! The helper commits to exact data space buckets without returning balances.

use super::*;
use iroha_data_model::asset::{AssetBalanceScope, AssetId};
use iroha_model_base::topology::DataSpaceId;
use iroha_torii_shared::route_catalog::private_settlement::TEST_NETWORK_TRANSPARENT_BALANCE_COMMITMENT;

const MAX_ASSETS: usize = 33;
const MAX_BYTES: usize = 8 * 1024;
const DOMAIN: &[u8] = b"iroha:test-network:private-settlement:transparent-balance-commitment:v1\0";

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
enum BalanceError {
    #[error("invalid test-network balance selection")]
    Selection,
    #[error("test-network balance encoding failed or exceeded its bound")]
    Encoding,
    #[error("test-network balance evidence requires local operator signing")]
    Signing,
    #[error("test-network balance evidence transport failed")]
    Transport,
    #[error("test-network balance evidence returned HTTP {0}")]
    Status(StatusCode),
    #[error("invalid test-network balance evidence response")]
    Response,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Evidence {
    format_version: u8,
    height: u64,
    commitment: Hash,
}

fn selection_body<'a>(
    assets: impl ExactSizeIterator<Item = &'a AssetId>,
) -> Result<Vec<u8>, BalanceError> {
    if !(1..=MAX_ASSETS).contains(&assets.len()) {
        return Err(BalanceError::Selection);
    }
    let assets: Vec<_> = assets.cloned().collect();
    if !assets.is_sorted_by(|a, b| a < b)
        || !assets.iter().all(|id| {
            matches!(id.scope(), AssetBalanceScope::Dataspace(space) if *space != DataSpaceId::UNIVERSAL)
        })
    {
        return Err(BalanceError::Selection);
    }
    norito::json::to_json_bounded_boxed(&assets, MAX_BYTES)
        .map(Vec::from)
        .map_err(|_| BalanceError::Encoding)
}

fn decode_evidence(response: &Response<Vec<u8>>) -> Result<(u64, Hash), BalanceError> {
    if response.status() != StatusCode::OK {
        return Err(BalanceError::Status(response.status()));
    }
    if response.body().len() > MAX_BYTES
        || exact_single_response_header_bytes(response, "cache-control").ok()
            != Some(b"private, no-store")
        || !exact_single_response_header_bytes(response, "content-type")
            .is_ok_and(Client::is_exact_json_content_type_bytes)
    {
        return Err(BalanceError::Response);
    }
    let evidence: Evidence =
        norito::json::from_slice(response.body()).map_err(|_| BalanceError::Response)?;
    if evidence.format_version != 1
        || evidence.height == 0
        || evidence.commitment == Hash::prehashed([0; Hash::LENGTH])
    {
        return Err(BalanceError::Response);
    }
    Ok((evidence.height, evidence.commitment))
}

impl Client {
    /// Read the height and transparent balance commitment of one local test validator.
    ///
    /// Supply 1 to 33 distinct non-universal data space buckets in strict
    /// [`AssetId`] order. Only these identifiers leave the client. The operator
    /// signature binds the exact JSON body. This digest describes a single State
    /// view. Compare against the expected rows at this height
    /// using [`Self::private_settlement_test_network_transparent_balance_digest_v1`].
    ///
    /// # Errors
    ///
    /// Fails on invalid order, scope or bounds, missing operator signing,
    /// non-loopback transport, HTTP refusal or malformed or cacheable evidence.
    pub fn private_settlement_test_network_transparent_balance_commitment_v1(
        &self,
        assets: &[AssetId],
    ) -> Result<(u64, Hash)> {
        let body = selection_body(assets.iter())?;
        let url = join_torii_url(
            &self.torii_url,
            TEST_NETWORK_TRANSPARENT_BALANCE_COMMITMENT.path(),
        );
        let request = self
            .operator_signed_request(HttpMethod::POST, url, body)
            .map_err(|_| BalanceError::Signing)?
            .header("Content-Type", APPLICATION_JSON)
            .header("Accept", APPLICATION_JSON)
            .direct_loopback()
            .max_response_bytes(MAX_BYTES);
        let response = self
            .send_builder(request)
            .map_err(|_| BalanceError::Transport)?;
        Ok(decode_evidence(&response)?)
    }

    /// Compute the expected commitment at the validator's returned height.
    ///
    /// Include each requested bucket exactly once, in the original order,
    /// including zero quantities. No network operation is performed.
    ///
    /// # Errors
    ///
    /// Fails on height zero, invalid selection, or failed canonical encoding.
    pub fn private_settlement_test_network_transparent_balance_digest_v1(
        height: u64,
        rows: &[(AssetId, Quantity)],
    ) -> Result<Hash> {
        if height == 0 {
            return Err(BalanceError::Selection.into());
        }
        selection_body(rows.iter().map(|(asset, _)| asset))?;
        let bytes = norito::encode_canonical(&rows.to_vec()).map_err(|_| BalanceError::Encoding)?;
        Ok(Hash::new_from_chunks(&[
            DOMAIN,
            &height.to_le_bytes(),
            &bytes,
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::evidence_http_tests::{
        base_url, capture_request, capture_requests, client_with_base_url,
    };
    use iroha_data_model::asset::AssetDefinitionId;
    use iroha_model_base::domain::DomainId;

    fn bucket(space: u64) -> AssetId {
        let definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("assets", "paynet").unwrap(),
            "cbdc".parse().unwrap(),
        );
        AssetId::with_scope(
            definition,
            iroha_test_samples::ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(DataSpaceId::new(space)),
        )
    }

    fn reply(evidence: Evidence) -> Response<Vec<u8>> {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", APPLICATION_JSON)
            .header("cache-control", "private, no-store")
            .body(norito::json::to_vec(&evidence).unwrap())
            .unwrap()
    }

    fn valid() -> Evidence {
        Evidence {
            format_version: 1,
            height: 7,
            commitment: Hash::new(b"test-only commitment"),
        }
    }

    #[test]
    fn signs_only_the_canonical_bounded_asset_vector_for_a_direct_peer() {
        let mut ids: Vec<_> = (1..=33).map(bucket).collect();
        ids.sort();
        let client = client_with_base_url(Url::parse("http://127.0.0.1:8080/").unwrap());
        let (answer, sent) = capture_request(reply(valid()), |transport| {
            client
                .with_test_http_transport(transport)
                .private_settlement_test_network_transparent_balance_commitment_v1(&ids)
        });
        assert_eq!(answer.unwrap(), (valid().height, valid().commitment));
        assert!(sent.direct_loopback);
        assert_eq!(sent.method, HttpMethod::POST);
        assert_eq!(
            sent.url.path(),
            "/v1/nexus/private-settlements/test-network/transparent-balance-commitment"
        );
        assert!(sent.url.query().is_none());
        assert!(sent.body.len() <= 8192);
        assert!(sent.body == norito::json::to_vec(&ids).unwrap());
        assert_eq!(sent.max_response_bytes, MAX_BYTES);
        for name in [
            HEADER_OPERATOR_PUBLIC_KEY,
            HEADER_OPERATOR_SIGNATURE,
            HEADER_OPERATOR_NONCE,
            HEADER_OPERATOR_TIMESTAMP_MS,
            "content-type",
            "accept",
        ] {
            let mut headers = sent
                .headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(name));
            let (_, value) = headers.next().expect("required header");
            assert!(!value.is_empty() && headers.next().is_none());
            if matches!(name, "content-type" | "accept") {
                assert!(value == APPLICATION_JSON);
            }
        }
    }

    #[test]
    fn invalid_selection_cannot_be_sent_or_hashed() {
        let first = bucket(1);
        let global = AssetId::new(first.definition().clone(), first.account().clone());
        let client = client_with_base_url(Url::parse("http://127.0.0.1:8080/").unwrap());
        let (_, sent) = capture_requests(reply(valid()), |transport| {
            let client = client.with_test_http_transport(transport);
            for assets in [
                vec![],
                (1..=34).map(bucket).collect(),
                vec![bucket(2), bucket(1)],
                vec![bucket(1), bucket(1)],
                vec![bucket(0)],
                vec![global],
            ] {
                let result = client
                    .private_settlement_test_network_transparent_balance_commitment_v1(&assets);
                let rows: Vec<_> = assets
                    .into_iter()
                    .map(|id| (id, Quantity::zero()))
                    .collect();
                for error in [
                    result.unwrap_err(),
                    Client::private_settlement_test_network_transparent_balance_digest_v1(7, &rows)
                        .unwrap_err(),
                ] {
                    assert_eq!(
                        error.downcast_ref::<BalanceError>(),
                        Some(&BalanceError::Selection)
                    );
                }
            }
        });
        assert!(sent.is_empty());
    }

    #[test]
    fn refuses_unsigned_or_nonlocal_evidence_before_dispatch() {
        let mut unsigned = client_with_base_url(Url::parse("http://127.0.0.1:8080/").unwrap());
        unsigned.operator_key_pair = None;
        for (client, failure) in [
            (unsigned, BalanceError::Signing),
            (client_with_base_url(base_url()), BalanceError::Transport),
        ] {
            let (result, sent) = capture_requests(reply(valid()), |transport| {
                client
                    .with_test_http_transport(transport)
                    .private_settlement_test_network_transparent_balance_commitment_v1(&[bucket(1)])
            });
            assert!(sent.is_empty());
            assert_eq!(
                result.unwrap_err().downcast_ref::<BalanceError>(),
                Some(&failure)
            );
        }
    }

    #[test]
    fn digest_binds_height_exact_bucket_order_and_zero_rows() {
        let digest = Client::private_settlement_test_network_transparent_balance_digest_v1;
        let rows = vec![(bucket(1), Quantity::one()), (bucket(16), Quantity::zero())];
        let expected = Hash::new_from_chunks(&[
            b"iroha:test-network:private-settlement:transparent-balance-commitment:v1\0",
            &7_u64.to_le_bytes(),
            &norito::encode_canonical(&rows).unwrap(),
        ]);
        assert_eq!(digest(7, &rows).unwrap(), expected);
        assert_ne!(digest(7, &rows[..1]).unwrap(), expected);
        assert_ne!(digest(8, &rows).unwrap(), expected);
        assert_ne!(
            digest(7, &[rows[0].clone(), (bucket(15), Quantity::zero())]).unwrap(),
            expected
        );
        assert_ne!(
            digest(7, &[rows[0].clone(), (bucket(16), Quantity::one())]).unwrap(),
            expected
        );
        assert_eq!(
            digest(0, &rows).unwrap_err().downcast_ref::<BalanceError>(),
            Some(&BalanceError::Selection)
        );
    }

    #[test]
    fn rejects_status_cache_and_schema_failures_without_echoing_server_values() {
        for status in [
            StatusCode::BAD_REQUEST,
            StatusCode::FORBIDDEN,
            StatusCode::CONFLICT,
            StatusCode::PAYLOAD_TOO_LARGE,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let mut response = reply(valid());
            *response.status_mut() = status;
            *response.body_mut() = b"untrusted diagnostic".to_vec();
            let error = decode_evidence(&response).unwrap_err();
            assert_eq!(error, BalanceError::Status(status));
            assert!(!error.to_string().contains("untrusted"));
        }
        let bad = Err(BalanceError::Response);
        for evidence in [
            Evidence {
                format_version: 2,
                ..valid()
            },
            Evidence {
                height: 0,
                ..valid()
            },
            Evidence {
                commitment: Hash::prehashed([0; Hash::LENGTH]),
                ..valid()
            },
        ] {
            assert_eq!(decode_evidence(&reply(evidence)), bad);
        }
        for (header, invalid) in [("cache-control", "public"), ("content-type", "text/plain")] {
            let mut response = reply(valid());
            response
                .headers_mut()
                .append(header, invalid.parse().unwrap());
            assert_eq!(decode_evidence(&response), bad);
            response
                .headers_mut()
                .insert(header, invalid.parse().unwrap());
            assert_eq!(decode_evidence(&response), bad);
            response.headers_mut().remove(header);
            assert_eq!(decode_evidence(&response), bad);
        }
        let mut response = reply(valid());
        response.body_mut().pop();
        response.body_mut().extend_from_slice(br#","extra":1}"#);
        assert_eq!(decode_evidence(&response), bad);
        *response.body_mut() = b"{}".to_vec();
        assert_eq!(decode_evidence(&response), bad);
        let mut padded = reply(valid());
        padded.body_mut().resize(MAX_BYTES + 1, b' ');
        assert_eq!(decode_evidence(&padded), bad);
    }
}
