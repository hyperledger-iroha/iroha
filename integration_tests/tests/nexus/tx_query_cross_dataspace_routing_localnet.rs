#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Focused wrong-dataspace Torii ingress regression for transaction and query routing.

use super::{
    localnet_npos::npos_override_transactions,
    multilane_fixture::{
        DS1_ID_U64, DS1_LANE_INDEX, DS1_MANIFEST_HASH, DS2_ID_U64, DS2_LANE_INDEX,
        DS2_MANIFEST_HASH, ExpectedLaneValidatorBinding, MULTILANE_TOTAL_PEERS as TOTAL_PEERS,
        MULTILANE_VALIDATORS_PER_LANE as VALIDATORS_PER_LANE, MultilaneConfigProfile, NEXUS_ALIAS,
        NEXUS_ID_U64, NEXUS_LANE_INDEX, assert_fixture_manifest_hashes,
        assert_multilane_policy_layout, deterministic_topology as fixture_topology,
        lane_validator_snapshot, multilane_config_table, multilane_da_proof_policy_bundle,
        multilane_genesis_transactions, nexus_fee_asset_definition_id,
        routed_url as build_routed_url, stake_asset_definition_id, stake_asset_id_literal,
        validator_authority_account, validator_authority_seed as indexed_seed,
    },
};

use std::{
    collections::BTreeSet,
    thread,
    time::{Duration, Instant},
};

use eyre::{Result, WrapErr, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    client::Client,
    crypto::Hash,
    data_model::{
        Level, ValidationFail,
        account::AccountId,
        asset::{AssetDefinitionId, AssetId},
        block::consensus_v2::SumeragiV2Status,
        da::commitment::DaProofPolicyBundle,
        domain::DomainId,
        isi::{InstructionBox, Log, space_directory::PublishSpaceDirectoryManifest},
        metadata::Metadata,
        nexus::{
            Allowance, AllowanceWindow, AssetPermissionManifest, CapabilityScope, DataSpaceId,
            LaneId, ManifestEffect, ManifestEntry, ManifestVersion, UniversalAccountId,
        },
        peer::PeerId,
        prelude::{FindAssetById, Quantity},
        transaction::{SignedTransaction, TransactionSubmissionReceipt},
    },
    query::QueryError,
};
use iroha_crypto::{Algorithm, KeyPair, Signature};
use iroha_data_model::query::error::{FindError, QueryExecutionFail};
use iroha_test_network::{NetworkBuilder, genesis_factory_with_post_topology};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use iroha_torii::{
    HEADER_ACCOUNT, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS, Method, Uri,
    canonical_request_signature_message, signature_header_value,
};
use norito::{decode_from_bytes, json::Value as JsonValue};
use reqwest::StatusCode as HttpStatusCode;
use tokio::time::sleep;

const STATUS_WAIT_TIMEOUT: Duration = Duration::from_secs(45);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(200);
const ALICE_WRONG_INGRESS_INDEX: usize = VALIDATORS_PER_LANE * 2;
const BOB_WRONG_INGRESS_INDEX: usize = VALIDATORS_PER_LANE;

fn routing_probe_gas_account_id() -> AccountId {
    ALICE_ID.clone()
}

#[derive(Debug)]
struct RoutedJsonResponse {
    status: HttpStatusCode,
    body: JsonValue,
    body_text: String,
    routed_by: Option<String>,
    route_lane_id: Option<String>,
    route_dataspace_id: Option<String>,
}

#[derive(Debug)]
struct RoutedTransactionSubmitResponse {
    status: HttpStatusCode,
    receipt: Option<TransactionSubmissionReceipt>,
    body_text: String,
    routed_by: Option<String>,
    route_lane_id: Option<String>,
    route_dataspace_id: Option<String>,
}

fn validator_authority_account_for_peer(index: usize) -> AccountId {
    validator_authority_account(
        0xC1,
        index,
        "fixture tx/query routing validator authority key",
    )
}

fn validator_authority_seed(index: usize) -> Vec<u8> {
    indexed_seed(0xC1, index)
}

fn expected_lane_binding_for_peer(index: usize, peer_id: &PeerId) -> ExpectedLaneValidatorBinding {
    ExpectedLaneValidatorBinding {
        validator: validator_authority_account_for_peer(index).to_string(),
        peer_id: peer_id.to_string(),
    }
}

fn localnet_builder() -> NetworkBuilder {
    let gas_account = routing_probe_gas_account_id()
        .canonical_i105()
        .expect("canonical I105 gas account literal");
    NetworkBuilder::new()
        .with_peers(TOTAL_PEERS)
        .without_npos_genesis_bootstrap()
        .with_genesis_block(|topology, topology_entries| {
            let post_topology =
                npos_multilane_genesis_post_topology_transactions(topology.as_ref());
            let mut genesis = genesis_factory_with_post_topology(
                npos_override_transactions(VALIDATORS_PER_LANE),
                post_topology,
                topology,
                topology_entries,
            );
            genesis
                .0
                .set_da_proof_policies(Some(multilane_da_proof_policy_bundle()));
            genesis
        })
        .with_config_table(multilane_config_table(
            MultilaneConfigProfile::Standard,
            ALICE_ID.to_string(),
            BOB_ID.to_string(),
            gas_account,
            stake_asset_id_literal(),
            VALIDATORS_PER_LANE as i64,
        ))
}
fn npos_multilane_genesis_post_topology_transactions(
    topology: &[PeerId],
) -> Vec<Vec<InstructionBox>> {
    multilane_genesis_transactions(
        topology,
        Quantity::from(100_u32),
        Quantity::from(200_u32),
        false,
        "fixture tx/query routing validator authority key",
    )
}

fn wait_for_active_lane_validators(
    client: &Client,
    lane_id: LaneId,
    expected_active: &BTreeSet<ExpectedLaneValidatorBinding>,
    context: &str,
) -> Result<()> {
    let started = Instant::now();
    let mut last_total = 0usize;
    let mut last_active = BTreeSet::new();
    while started.elapsed() <= STATUS_WAIT_TIMEOUT {
        let snapshot = client
            .get_public_lane_validators(lane_id)
            .map_err(|err| eyre!(err))?;
        let (total, active) = lane_validator_snapshot(&snapshot, context)?;
        last_total = total;
        last_active = active.clone();
        if total == expected_active.len() && active == *expected_active {
            return Ok(());
        }
        thread::sleep(STATUS_POLL_INTERVAL);
    }

    Err(eyre!(
        "{context}: timed out waiting for active validators on lane {lane_id}; expected total {} active {:?}, observed total {} active {:?}",
        expected_active.len(),
        expected_active,
        last_total,
        last_active
    ))
}

fn wait_for_height(client: &Client, target_height: u64, context: &str) -> Result<SumeragiV2Status> {
    let started = Instant::now();
    let mut last_height = 0;
    let mut last_error: Option<String> = None;
    while started.elapsed() <= STATUS_WAIT_TIMEOUT {
        match client.get_sumeragi_status() {
            Ok(status) => {
                last_height = status.last_committed_height;
                if status.last_committed_height >= target_height {
                    return Ok(status);
                }
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
        thread::sleep(STATUS_POLL_INTERVAL);
    }

    let suffix = last_error
        .map(|err| format!("; last status query error: {err}"))
        .unwrap_or_default();
    Err(eyre!(
        "{context}: timed out waiting for block height >= {target_height}; last observed {last_height}{suffix}"
    ))
}

fn asset_balance(client: &Client, asset_id: &AssetId) -> Result<Quantity> {
    match client.query_single(FindAssetById::new(asset_id.clone())) {
        Ok(asset) => Ok(asset.value().clone()),
        Err(QueryError::Validation(ValidationFail::QueryFailed(
            QueryExecutionFail::Find(FindError::Asset(_)) | QueryExecutionFail::NotFound,
        ))) => Ok(Quantity::zero()),
        Err(err) => Err(eyre!(err)),
    }
}

fn routed_header_string(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

fn routed_response_context(
    status: HttpStatusCode,
    headers: &reqwest::header::HeaderMap,
    path_segments: &[String],
    query_pairs: &[(String, String)],
) -> String {
    let path = if path_segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", path_segments.join("/"))
    };
    let query = if query_pairs.is_empty() {
        String::new()
    } else {
        let encoded = query_pairs
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        format!("?{encoded}")
    };
    format!(
        "status={status}, path={path}{query}, routed_by={:?}, route_lane_id={:?}, route_dataspace_id={:?}",
        routed_header_string(headers, "x-iroha-routed-by"),
        routed_header_string(headers, "x-iroha-route-lane-id"),
        routed_header_string(headers, "x-iroha-route-dataspace-id"),
    )
}

fn routed_json_empty_body_is_transient(status: HttpStatusCode, body: &[u8]) -> bool {
    body.is_empty()
        && matches!(
            status,
            HttpStatusCode::REQUEST_TIMEOUT
                | HttpStatusCode::BAD_GATEWAY
                | HttpStatusCode::SERVICE_UNAVAILABLE
                | HttpStatusCode::GATEWAY_TIMEOUT
        )
}

fn routed_json_response_is_transient(response: &RoutedJsonResponse) -> bool {
    response.body.is_null()
        && routed_json_empty_body_is_transient(response.status, response.body_text.as_bytes())
}

fn routed_submit_response_is_transient(response: &RoutedTransactionSubmitResponse) -> bool {
    if routed_json_empty_body_is_transient(response.status, response.body_text.as_bytes()) {
        return true;
    }
    if response.status == HttpStatusCode::NOT_FOUND && response.body_text.is_empty() {
        return true;
    }
    matches!(
        response.status,
        HttpStatusCode::NOT_FOUND | HttpStatusCode::SERVICE_UNAVAILABLE
    ) && response.body_text.contains("route_unavailable")
}

fn add_client_headers(
    client: &Client,
    mut request: reqwest::RequestBuilder,
    include_content_type: bool,
    include_account_header: bool,
) -> reqwest::RequestBuilder {
    for (name, value) in &client.headers {
        if !include_content_type && name.eq_ignore_ascii_case("content-type") {
            continue;
        }
        if !include_account_header && name.eq_ignore_ascii_case("x-iroha-account") {
            continue;
        }
        request = request.header(name, value);
    }
    request
}

fn encode_versioned_signed_transaction(transaction: &SignedTransaction) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(1);
    bytes.push(1);
    bytes.extend(norito::codec::encode_adaptive(transaction));
    bytes
}

fn routed_http_client() -> reqwest::Client {
    integration_tests::http::client_with_timeout(iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT)
}

async fn decode_routed_json_response(
    response: reqwest::Response,
    path_segments: &[String],
    query_pairs: &[(String, String)],
) -> Result<RoutedJsonResponse> {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    let body_text = String::from_utf8_lossy(&body).into_owned();
    let response_context = routed_response_context(status, &headers, path_segments, query_pairs);
    let body = if routed_json_empty_body_is_transient(status, &body) {
        JsonValue::Null
    } else {
        norito::json::from_slice(&body)
            .wrap_err_with(|| format!("decode JSON body ({response_context}): {body_text}"))?
    };
    Ok(RoutedJsonResponse {
        status,
        body,
        body_text,
        routed_by: routed_header_string(&headers, "x-iroha-routed-by"),
        route_lane_id: routed_header_string(&headers, "x-iroha-route-lane-id"),
        route_dataspace_id: routed_header_string(&headers, "x-iroha-route-dataspace-id"),
    })
}

async fn torii_json_get(
    client: &Client,
    path_segments: &[String],
    query_pairs: &[(String, String)],
) -> Result<RoutedJsonResponse> {
    let url = build_routed_url(client, path_segments, query_pairs)?;
    let request = routed_http_client()
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json");
    let response = add_client_headers(client, request, true, true)
        .send()
        .await?;
    decode_routed_json_response(response, path_segments, query_pairs).await
}

async fn torii_json_get_as_account(
    client: &Client,
    account: &AccountId,
    path_segments: &[String],
    query_pairs: &[(String, String)],
) -> Result<RoutedJsonResponse> {
    let url = build_routed_url(client, path_segments, query_pairs)?;
    let uri: Uri = url
        .as_str()
        .parse()
        .wrap_err("parse canonical app-api URI")?;
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .wrap_err("derive canonical auth timestamp")?
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    let nonce = format!("nexus-app-api-{timestamp_ms}-{}", Hash::new(url.as_str()));
    let message =
        canonical_request_signature_message(&Method::GET, &uri, &[], timestamp_ms, &nonce);
    let signature = Signature::try_new(client.key_pair.private_key(), &message)
        .wrap_err("sign canonical app-api request")?;
    let response = routed_http_client()
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(HEADER_ACCOUNT, account.to_string())
        .header(HEADER_SIGNATURE, signature_header_value(&signature))
        .header(HEADER_TIMESTAMP_MS, timestamp_ms.to_string())
        .header(HEADER_NONCE, nonce)
        .send()
        .await?;
    decode_routed_json_response(response, path_segments, query_pairs).await
}

async fn wait_for_torii_json_get(
    client: &Client,
    account: Option<&AccountId>,
    path_segments: &[String],
    query_pairs: &[(String, String)],
    context: &str,
) -> Result<RoutedJsonResponse> {
    let started = Instant::now();
    let mut last_error: Option<String> = None;
    while started.elapsed() <= STATUS_WAIT_TIMEOUT {
        let response = match account {
            Some(account) => {
                torii_json_get_as_account(client, account, path_segments, query_pairs).await
            }
            None => torii_json_get(client, path_segments, query_pairs).await,
        };
        match response {
            Ok(response) if !routed_json_response_is_transient(&response) => return Ok(response),
            Ok(response) => {
                last_error = Some(format!(
                    "transient routed JSON response status {} body `{}`",
                    response.status, response.body_text
                ));
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
        sleep(STATUS_POLL_INTERVAL).await;
    }
    let suffix = last_error
        .map(|err| format!("; last routed JSON error: {err}"))
        .unwrap_or_default();
    Err(eyre!(
        "{context}: timed out waiting for routed JSON response{suffix}"
    ))
}

async fn submit_transaction_raw(
    client: &Client,
    transaction: &SignedTransaction,
) -> Result<RoutedTransactionSubmitResponse> {
    let request = routed_http_client()
        .post(
            client
                .torii_url
                .join("v1/pipeline/transactions")
                .wrap_err("compose /v1/pipeline/transactions URL")?,
        )
        .header(reqwest::header::CONTENT_TYPE, "application/x-norito")
        .body(encode_versioned_signed_transaction(transaction));
    let response = add_client_headers(client, request, false, true)
        .send()
        .await?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await?;
    let body_text = String::from_utf8_lossy(&body).into_owned();
    let receipt = if status == HttpStatusCode::ACCEPTED {
        Some(decode_from_bytes::<TransactionSubmissionReceipt>(&body)?)
    } else {
        None
    };

    Ok(RoutedTransactionSubmitResponse {
        status,
        receipt,
        body_text,
        routed_by: routed_header_string(&headers, "x-iroha-routed-by"),
        route_lane_id: routed_header_string(&headers, "x-iroha-route-lane-id"),
        route_dataspace_id: routed_header_string(&headers, "x-iroha-route-dataspace-id"),
    })
}

async fn submit_transaction_and_expect_route(
    submitter: &Client,
    _confirmation_client: &Client,
    transaction: &SignedTransaction,
    expected_lane_id: LaneId,
    expected_dataspace_id: DataSpaceId,
    context: &str,
) -> Result<TransactionSubmissionReceipt> {
    let started = Instant::now();
    let response = loop {
        let response = submit_transaction_raw(submitter, transaction).await?;
        if response.status == HttpStatusCode::ACCEPTED
            || !routed_submit_response_is_transient(&response)
            || started.elapsed() >= STATUS_WAIT_TIMEOUT
        {
            break response;
        }
        sleep(STATUS_POLL_INTERVAL).await;
    };
    ensure!(
        response.status == HttpStatusCode::ACCEPTED,
        "{context}: expected 202 Accepted, observed {} body `{}`",
        response.status,
        response.body_text
    );
    ensure!(
        response.routed_by.as_deref() == Some("proxy"),
        "{context}: expected proxy routing, observed {:?}",
        response.routed_by
    );
    ensure!(
        response.route_lane_id.as_deref() == Some(expected_lane_id.as_u32().to_string().as_str()),
        "{context}: expected routed lane {}, observed {:?}",
        expected_lane_id.as_u32(),
        response.route_lane_id
    );
    ensure!(
        response.route_dataspace_id.as_deref()
            == Some(expected_dataspace_id.as_u64().to_string().as_str()),
        "{context}: expected routed dataspace {}, observed {:?}",
        expected_dataspace_id.as_u64(),
        response.route_dataspace_id
    );

    let receipt = response
        .receipt
        .ok_or_else(|| eyre!("{context}: missing transaction submission receipt"))?;
    Ok(receipt)
}

fn expect_proxy_route_headers(
    response: &RoutedJsonResponse,
    expected_lane_id: LaneId,
    expected_dataspace_id: DataSpaceId,
    context: &str,
) -> Result<()> {
    ensure!(
        response.routed_by.as_deref() == Some("proxy"),
        "{context}: expected proxied read, observed {:?}",
        response.routed_by
    );
    ensure!(
        response.route_lane_id.as_deref() == Some(expected_lane_id.as_u32().to_string().as_str()),
        "{context}: expected routed lane {}, observed {:?}",
        expected_lane_id.as_u32(),
        response.route_lane_id
    );
    ensure!(
        response.route_dataspace_id.as_deref()
            == Some(expected_dataspace_id.as_u64().to_string().as_str()),
        "{context}: expected routed dataspace {}, observed {:?}",
        expected_dataspace_id.as_u64(),
        response.route_dataspace_id
    );
    Ok(())
}

fn expect_proxy_fanout_headers(response: &RoutedJsonResponse, context: &str) -> Result<()> {
    ensure!(
        response.routed_by.as_deref() == Some("proxy"),
        "{context}: expected proxied fanout read, observed {:?}",
        response.routed_by
    );
    ensure!(
        response.route_lane_id.is_none(),
        "{context}: fanout response should not expose singular route lane {:?}",
        response.route_lane_id
    );
    ensure!(
        response.route_dataspace_id.is_none(),
        "{context}: fanout response should not expose singular route dataspace {:?}",
        response.route_dataspace_id
    );
    Ok(())
}

fn permission_response_contains(
    body: &JsonValue,
    permission_name: &str,
    payload_matches: impl Fn(&JsonValue) -> bool,
    context: &str,
) -> Result<bool> {
    let items = body
        .get("items")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| eyre!("{context}: permission response missing items array"))?;
    Ok(items.iter().any(|item| {
        item.get("name").and_then(JsonValue::as_str) == Some(permission_name)
            && item.get("payload").is_some_and(&payload_matches)
    }))
}

fn manifest_response_contains_status(
    body: &JsonValue,
    dataspace_id: DataSpaceId,
    expected_status: &str,
    context: &str,
) -> Result<bool> {
    let manifests = body
        .get("manifests")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| eyre!("{context}: manifest response missing manifests array"))?;
    Ok(manifests.iter().any(|record| {
        record.get("dataspace_id").and_then(JsonValue::as_u64) == Some(dataspace_id.as_u64())
            && record.get("status").and_then(JsonValue::as_str) == Some(expected_status)
    }))
}

fn manifest_response_contains_dataspace(
    body: &JsonValue,
    dataspace_id: DataSpaceId,
    context: &str,
) -> Result<bool> {
    let manifests = body
        .get("manifests")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| eyre!("{context}: manifest response missing manifests array"))?;
    Ok(manifests.iter().any(|record| {
        record.get("dataspace_id").and_then(JsonValue::as_u64) == Some(dataspace_id.as_u64())
    }))
}

async fn wait_for_manifest_api_absence(
    client: &Client,
    uaid_literal: &str,
    dataspace_id: DataSpaceId,
    expected_lane_id: LaneId,
    context: &str,
) -> Result<()> {
    let started = Instant::now();
    let mut last_body = String::new();
    let mut last_error: Option<String> = None;

    while started.elapsed() <= STATUS_WAIT_TIMEOUT {
        match torii_json_get(
            client,
            &[
                "v1".to_owned(),
                "space-directory".to_owned(),
                "uaids".to_owned(),
                uaid_literal.to_owned(),
                "manifests".to_owned(),
            ],
            &[("dataspace".to_owned(), dataspace_id.as_u64().to_string())],
        )
        .await
        {
            Ok(response) => {
                last_body = response.body_text.clone();
                match response.status {
                    HttpStatusCode::OK => {
                        expect_proxy_route_headers(
                            &response,
                            expected_lane_id,
                            dataspace_id,
                            context,
                        )?;
                        if !manifest_response_contains_dataspace(
                            &response.body,
                            dataspace_id,
                            context,
                        )? {
                            return Ok(());
                        }
                        last_error = None;
                    }
                    HttpStatusCode::NOT_FOUND => {
                        if let Some(lane_id) = response.route_lane_id.as_deref() {
                            ensure!(
                                lane_id == expected_lane_id.as_u32().to_string(),
                                "{context}: manifests absence reported unexpected lane {lane_id}"
                            );
                        }
                        if let Some(observed_dataspace_id) = response.route_dataspace_id.as_deref()
                        {
                            ensure!(
                                observed_dataspace_id == dataspace_id.as_u64().to_string(),
                                "{context}: manifests absence reported unexpected dataspace {observed_dataspace_id}"
                            );
                        }
                        return Ok(());
                    }
                    _ => {
                        last_error = Some(format!(
                            "unexpected status {} body `{}`",
                            response.status, response.body_text
                        ));
                    }
                }
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }

        tokio::time::sleep(STATUS_POLL_INTERVAL).await;
    }

    let suffix = last_error
        .map(|err| format!("; last manifests API error: {err}"))
        .unwrap_or_default();
    Err(eyre!(
        "{context}: timed out waiting for manifest absence on UAID {uaid_literal}; last body `{last_body}`{suffix}"
    ))
}

fn account_assets_response_contains(
    body: &JsonValue,
    asset_definition_id: &AssetDefinitionId,
    context: &str,
) -> Result<bool> {
    let expected = asset_definition_id.to_string();
    let items = body
        .get("items")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| eyre!("{context}: account assets response missing items array"))?;
    Ok(items
        .iter()
        .any(|item| item.get("asset").and_then(JsonValue::as_str) == Some(expected.as_str())))
}

#[test]
fn tx_query_cross_dataspace_routing_genesis_preexecution_smoke() {
    let _guard = sandbox::serial_guard();
    let _network = localnet_builder().build();
}

#[test]
fn wrong_dataspace_ingress_routes_transactions_and_queries_across_permission_models() -> Result<()>
{
    let context = stringify!(
        wrong_dataspace_ingress_routes_transactions_and_queries_across_permission_models
    );
    let Some((network, rt)) = sandbox::start_network_blocking_or_skip(localnet_builder(), context)?
    else {
        return Ok(());
    };

    let alice = network.client();
    let bob = network
        .peer()
        .client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());

    let peers = network.peers();
    ensure!(
        peers.len() == TOTAL_PEERS,
        "expected {TOTAL_PEERS} peers for cross-dataspace topology, got {}",
        peers.len()
    );

    let expected_nexus_validators: BTreeSet<_> = peers
        .iter()
        .enumerate()
        .take(VALIDATORS_PER_LANE)
        .map(|(index, peer)| expected_lane_binding_for_peer(index, &peer.id()))
        .collect();
    let expected_ds1_validators: BTreeSet<_> = peers
        .iter()
        .enumerate()
        .skip(VALIDATORS_PER_LANE)
        .take(VALIDATORS_PER_LANE)
        .map(|(index, peer)| expected_lane_binding_for_peer(index, &peer.id()))
        .collect();
    let expected_ds2_validators: BTreeSet<_> = peers
        .iter()
        .enumerate()
        .skip(VALIDATORS_PER_LANE * 2)
        .take(VALIDATORS_PER_LANE)
        .map(|(index, peer)| expected_lane_binding_for_peer(index, &peer.id()))
        .collect();

    wait_for_active_lane_validators(
        &alice,
        LaneId::new(NEXUS_LANE_INDEX),
        &expected_nexus_validators,
        "nexus lane validator activation",
    )?;
    wait_for_active_lane_validators(
        &alice,
        LaneId::new(DS1_LANE_INDEX),
        &expected_ds1_validators,
        "ds1 lane validator activation",
    )?;
    wait_for_active_lane_validators(
        &alice,
        LaneId::new(DS2_LANE_INDEX),
        &expected_ds2_validators,
        "ds2 lane validator activation",
    )?;

    let lane_sync_height = alice
        .get_sumeragi_status()
        .map_err(|err| eyre!(err))?
        .last_committed_height;
    wait_for_height(
        &bob,
        lane_sync_height,
        "lane validator activation propagation on bob",
    )?;

    ensure!(
        (VALIDATORS_PER_LANE * 2..TOTAL_PEERS).contains(&ALICE_WRONG_INGRESS_INDEX),
        "alice wrong-dataspace ingress index must point into the ds2 lane"
    );
    ensure!(
        (VALIDATORS_PER_LANE..VALIDATORS_PER_LANE * 2).contains(&BOB_WRONG_INGRESS_INDEX),
        "bob wrong-dataspace ingress index must point into the ds1 lane"
    );

    let alice_via_ds2 =
        peers[ALICE_WRONG_INGRESS_INDEX].client_for(&ALICE_ID, ALICE_KEYPAIR.private_key().clone());
    let alice_on_ds1 =
        peers[BOB_WRONG_INGRESS_INDEX].client_for(&ALICE_ID, ALICE_KEYPAIR.private_key().clone());
    let alice_on_ds2 =
        peers[ALICE_WRONG_INGRESS_INDEX].client_for(&ALICE_ID, ALICE_KEYPAIR.private_key().clone());
    let bob_via_ds1 =
        peers[BOB_WRONG_INGRESS_INDEX].client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
    let bob_on_ds2 =
        peers[ALICE_WRONG_INGRESS_INDEX].client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
    wait_for_height(
        &alice_via_ds2,
        lane_sync_height,
        "lane validator activation propagation on alice ds2 ingress",
    )?;
    wait_for_height(
        &alice_on_ds1,
        lane_sync_height,
        "lane validator activation propagation on alice ds1 authoritative client",
    )?;
    wait_for_height(
        &alice_on_ds2,
        lane_sync_height,
        "lane validator activation propagation on alice ds2 authoritative client",
    )?;
    wait_for_height(
        &bob_via_ds1,
        lane_sync_height,
        "lane validator activation propagation on bob ds1 ingress",
    )?;
    wait_for_height(
        &bob_on_ds2,
        lane_sync_height,
        "lane validator activation propagation on bob ds2 authoritative client",
    )?;

    let ds1_lane_id = LaneId::new(DS1_LANE_INDEX);
    let ds2_lane_id = LaneId::new(DS2_LANE_INDEX);
    let ds1_dataspace_id = DataSpaceId::new(DS1_ID_U64);
    let ds2_dataspace_id = DataSpaceId::new(DS2_ID_U64);

    let ds1_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").expect("asset definition domain"),
        "ds1coin".parse().expect("asset definition name"),
    );
    let ds2_asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").expect("asset definition domain"),
        "ds2coin".parse().expect("asset definition name"),
    );
    let alice_ds1_asset = AssetId::new(ds1_asset_definition_id.clone(), ALICE_ID.clone());
    let bob_ds2_asset = AssetId::new(ds2_asset_definition_id.clone(), BOB_ID.clone());

    rt.block_on(async {
        let alice_probe = alice_via_ds2.build_transaction(
            [InstructionBox::from(Log::new(
                Level::INFO,
                "wrong ingress route probe ds1".to_owned(),
            ))],
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        );
        submit_transaction_and_expect_route(
            &alice_via_ds2,
            &alice_on_ds1,
            &alice_probe,
            ds1_lane_id,
            ds1_dataspace_id,
            "alice tx via ds2 should route to ds1",
        )
        .await?;

        let bob_probe = bob_via_ds1.build_transaction(
            [InstructionBox::from(Log::new(
                Level::INFO,
                "wrong ingress route probe ds2".to_owned(),
            ))],
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            Metadata::default(),
        );
        submit_transaction_and_expect_route(
            &bob_via_ds1,
            &bob_on_ds2,
            &bob_probe,
            ds2_lane_id,
            ds2_dataspace_id,
            "bob tx via ds1 should route to ds2",
        )
        .await?;

        Ok::<(), eyre::Report>(())
    })?;

    ensure!(
        asset_balance(&alice_via_ds2, &alice_ds1_asset)? == Quantity::from(100_u32),
        "alice signed query through ds2 ingress did not route to ds1"
    );
    ensure!(
        asset_balance(&bob_via_ds1, &bob_ds2_asset)? == Quantity::from(200_u32),
        "bob signed query through ds1 ingress did not route to ds2"
    );

    let alice_account = rt.block_on(wait_for_torii_json_get(
        &alice_via_ds2,
        None,
        &["v1".to_owned(), "accounts".to_owned(), ALICE_ID.to_string()],
        &[],
        "alice account GET through ds2 ingress",
    ))?;
    ensure!(
        alice_account.status == HttpStatusCode::OK,
        "alice account GET through ds2 ingress failed with {} body `{}`",
        alice_account.status,
        alice_account.body_text
    );
    expect_proxy_fanout_headers(
        &alice_account,
        "alice account GET through ds2 ingress should fan out globally",
    )?;
    ensure!(
        alice_account
            .body
            .get("account_id")
            .and_then(JsonValue::as_str)
            == Some(ALICE_ID.to_string().as_str()),
        "alice account GET through ds2 ingress did not return alice's canonical account id"
    );

    let alice_assets = rt.block_on(wait_for_torii_json_get(
        &alice_via_ds2,
        Some(&ALICE_ID),
        &[
            "v1".to_owned(),
            "accounts".to_owned(),
            ALICE_ID.to_string(),
            "assets".to_owned(),
        ],
        &[],
        "alice assets query through ds2 ingress",
    ))?;
    ensure!(
        alice_assets.status == HttpStatusCode::OK,
        "alice assets query through ds2 ingress failed with {} body `{}`",
        alice_assets.status,
        alice_assets.body_text
    );
    expect_proxy_fanout_headers(&alice_assets, "alice assets query through ds2 ingress")?;
    ensure!(
        account_assets_response_contains(
            &alice_assets.body,
            &ds1_asset_definition_id,
            "alice assets query",
        )?,
        "alice assets query through ds2 ingress did not include ds1 asset definition"
    );

    let bob_assets = rt.block_on(wait_for_torii_json_get(
        &bob_via_ds1,
        Some(&BOB_ID),
        &[
            "v1".to_owned(),
            "accounts".to_owned(),
            BOB_ID.to_string(),
            "assets".to_owned(),
        ],
        &[],
        "bob assets query through ds1 ingress",
    ))?;
    ensure!(
        bob_assets.status == HttpStatusCode::OK,
        "bob assets query through ds1 ingress failed with {} body `{}`",
        bob_assets.status,
        bob_assets.body_text
    );
    expect_proxy_fanout_headers(&bob_assets, "bob assets query through ds1 ingress")?;
    ensure!(
        account_assets_response_contains(
            &bob_assets.body,
            &ds2_asset_definition_id,
            "bob assets query",
        )?,
        "bob assets query through ds1 ingress did not include ds2 asset definition"
    );

    let alice_assets_hidden_from_bob = rt.block_on(wait_for_torii_json_get(
        &bob_via_ds1,
        Some(&BOB_ID),
        &[
            "v1".to_owned(),
            "accounts".to_owned(),
            ALICE_ID.to_string(),
            "assets".to_owned(),
        ],
        &[],
        "alice assets query as bob through ds1 ingress",
    ))?;
    ensure!(
        alice_assets_hidden_from_bob.status == HttpStatusCode::OK,
        "alice assets query as bob through ds1 ingress failed with {} body `{}`",
        alice_assets_hidden_from_bob.status,
        alice_assets_hidden_from_bob.body_text
    );
    expect_proxy_fanout_headers(
        &alice_assets_hidden_from_bob,
        "alice assets query as bob through ds1 ingress",
    )?;

    let manifest_uaid =
        UniversalAccountId::from_hash(Hash::new(b"wrong-ingress-ds2-manifest-routing"));
    let manifest_uaid_literal = manifest_uaid.to_string();
    let ds2_manifest = AssetPermissionManifest {
        version: ManifestVersion::V1,
        uaid: manifest_uaid,
        dataspace: ds2_dataspace_id,
        issued_ms: 1,
        activation_epoch: 1,
        expiry_epoch: None,
        entries: vec![ManifestEntry {
            scope: CapabilityScope {
                dataspace: Some(ds2_dataspace_id),
                program: None,
                method: None,
                asset: None,
                role: None,
            },
            effect: ManifestEffect::Allow(Allowance {
                max_amount: Some(Quantity::from(1_u32)),
                window: AllowanceWindow::PerDay,
            }),
            notes: Some("wrong ingress manifest routing regression".to_owned()),
        }],
    };

    let manifests_before = rt.block_on(wait_for_torii_json_get(
        &bob_via_ds1,
        None,
        &[
            "v1".to_owned(),
            "space-directory".to_owned(),
            "uaids".to_owned(),
            manifest_uaid_literal.clone(),
            "manifests".to_owned(),
        ],
        &[(
            "dataspace".to_owned(),
            ds2_dataspace_id.as_u64().to_string(),
        )],
        "initial manifests read through ds1 ingress",
    ))?;
    ensure!(
        manifests_before.status == HttpStatusCode::OK,
        "initial manifests read through ds1 ingress failed with {} body `{}`",
        manifests_before.status,
        manifests_before.body_text
    );
    expect_proxy_route_headers(
        &manifests_before,
        ds2_lane_id,
        ds2_dataspace_id,
        "initial ds2 manifest read through ds1 ingress",
    )?;
    ensure!(
        !manifest_response_contains_status(
            &manifests_before.body,
            ds2_dataspace_id,
            "Active",
            "initial ds2 manifest read",
        )?,
        "manifest should not exist before publish"
    );

    let bob_manifest_permissions_api_before = rt.block_on(wait_for_torii_json_get(
        &bob_via_ds1,
        Some(&BOB_ID),
        &[
            "v1".to_owned(),
            "accounts".to_owned(),
            BOB_ID.to_string(),
            "permissions".to_owned(),
        ],
        &[],
        "bob manifest permissions query through ds1 ingress",
    ))?;
    ensure!(
        bob_manifest_permissions_api_before.status == HttpStatusCode::OK,
        "bob manifest permissions query through ds1 ingress failed with {} body `{}`",
        bob_manifest_permissions_api_before.status,
        bob_manifest_permissions_api_before.body_text
    );
    expect_proxy_fanout_headers(
        &bob_manifest_permissions_api_before,
        "bob manifest permissions query before grant",
    )?;
    ensure!(
        !permission_response_contains(
            &bob_manifest_permissions_api_before.body,
            "CanPublishSpaceDirectoryManifest",
            |payload| {
                payload.get("dataspace").and_then(JsonValue::as_u64)
                    == Some(ds2_dataspace_id.as_u64())
            },
            "bob manifest permissions app api before grant",
        )?,
        "bob should not expose ds2 manifest publish permission before grant"
    );

    let unauthorized_publish_tx = bob_via_ds1.build_transaction(
        [InstructionBox::from(PublishSpaceDirectoryManifest {
            manifest: ds2_manifest.clone(),
        })],
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
    );
    rt.block_on(submit_transaction_and_expect_route(
        &bob_via_ds1,
        &bob_on_ds2,
        &unauthorized_publish_tx,
        ds2_lane_id,
        ds2_dataspace_id,
        "bob unauthorized manifest publish via ds1 ingress should reject on ds2",
    ))?;
    rt.block_on(wait_for_manifest_api_absence(
        &bob_via_ds1,
        &manifest_uaid_literal,
        ds2_dataspace_id,
        ds2_lane_id,
        "manifest must remain absent after unauthorized publish through wrong ingress",
    ))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        ALICE_ID, ALICE_KEYPAIR, AccountId, Algorithm, AssetDefinitionId, DS1_ID_U64,
        DS1_LANE_INDEX, DS1_MANIFEST_HASH, DS2_ID_U64, DS2_LANE_INDEX, DS2_MANIFEST_HASH,
        DataSpaceId, DomainId, ExpectedLaneValidatorBinding, KeyPair, LaneId, Level, Log,
        NEXUS_ALIAS, NEXUS_ID_U64, NEXUS_LANE_INDEX, PeerId, RoutedJsonResponse,
        RoutedTransactionSubmitResponse, SignedTransaction, TOTAL_PEERS,
        account_assets_response_contains, assert_fixture_manifest_hashes,
        assert_multilane_policy_layout, encode_versioned_signed_transaction,
        expect_proxy_fanout_headers, expect_proxy_route_headers, expected_lane_binding_for_peer,
        lane_validator_snapshot, manifest_response_contains_dataspace,
        manifest_response_contains_status, multilane_da_proof_policy_bundle,
        nexus_fee_asset_definition_id, npos_multilane_genesis_post_topology_transactions,
        permission_response_contains, routed_header_string, routed_json_empty_body_is_transient,
        routed_json_response_is_transient, routed_response_context, routing_probe_gas_account_id,
        stake_asset_definition_id, stake_asset_id_literal, validator_authority_account_for_peer,
        validator_authority_seed,
    };
    use iroha::data_model::{
        ChainId, da::commitment::DaProofPolicyBundle, transaction::TransactionBuilder,
    };
    use norito::{core::DecodeFromSlice, json::Value as JsonValue};
    use reqwest::{
        StatusCode as HttpStatusCode,
        header::{HeaderMap, HeaderValue},
    };
    use std::panic;

    fn routed_json_response(
        status: HttpStatusCode,
        body: JsonValue,
        body_text: &str,
    ) -> RoutedJsonResponse {
        RoutedJsonResponse {
            status,
            body,
            body_text: body_text.to_owned(),
            routed_by: None,
            route_lane_id: None,
            route_dataspace_id: None,
        }
    }

    fn routed_json_response_with_route(
        routed_by: Option<&str>,
        route_lane_id: Option<&str>,
        route_dataspace_id: Option<&str>,
    ) -> RoutedJsonResponse {
        RoutedJsonResponse {
            status: HttpStatusCode::OK,
            body: JsonValue::Null,
            body_text: String::new(),
            routed_by: routed_by.map(ToOwned::to_owned),
            route_lane_id: route_lane_id.map(ToOwned::to_owned),
            route_dataspace_id: route_dataspace_id.map(ToOwned::to_owned),
        }
    }

    fn assert_ds1_proxy_route_error(
        response: RoutedJsonResponse,
        context: &str,
        expected_error: &str,
    ) {
        let err = expect_proxy_route_headers(
            &response,
            LaneId::new(DS1_LANE_INDEX),
            DataSpaceId::new(DS1_ID_U64),
            context,
        )
        .expect_err(context);
        assert!(
            err.to_string().contains(expected_error),
            "expected `{expected_error}` in `{err}`"
        );
    }

    fn assert_submit_transient(
        body_text: &str,
        routed_by: Option<&str>,
        route_lane_id: Option<u32>,
        route_dataspace_id: Option<u64>,
        expected: bool,
    ) {
        let response = RoutedTransactionSubmitResponse {
            status: HttpStatusCode::NOT_FOUND,
            receipt: None,
            body_text: body_text.to_owned(),
            routed_by: routed_by.map(str::to_owned),
            route_lane_id: route_lane_id.map(|lane| lane.to_string()),
            route_dataspace_id: route_dataspace_id.map(|dataspace| dataspace.to_string()),
        };
        assert_eq!(
            super::routed_submit_response_is_transient(&response),
            expected
        );
    }

    fn ds2_asset_definition_id() -> AssetDefinitionId {
        AssetDefinitionId::new(
            DomainId::try_new("nexus", "universal").expect("asset domain"),
            "ds2coin".parse().expect("asset name"),
        )
    }

    fn deterministic_topology(peer_count: usize) -> Vec<PeerId> {
        super::fixture_topology(
            0xE1,
            peer_count,
            "fixture tx/query routing topology peer key",
        )
    }

    #[test]
    fn dataspace_fixture_manifest_hashes_derive_config_ids() {
        assert_fixture_manifest_hashes();
    }

    #[test]
    fn fixture_asset_helpers_keep_stake_and_fee_ids_distinct() {
        let stake_definition_id = stake_asset_definition_id();
        let fee_definition_id = nexus_fee_asset_definition_id();

        assert_eq!(stake_asset_id_literal(), stake_definition_id.to_string());
        assert_ne!(
            stake_definition_id.to_string(),
            fee_definition_id.to_string(),
            "stake and fee helpers should preserve their separate asset-definition domains"
        );
    }

    #[test]
    fn multilane_da_policy_bundle_matches_wrong_ingress_topology() {
        assert_multilane_policy_layout();
    }

    #[test]
    fn multilane_da_policy_bundle_hash_changes_when_policy_order_changes() {
        let bundle = multilane_da_proof_policy_bundle();
        let mut reversed_policies = bundle.policies.clone();
        reversed_policies.reverse();
        let reversed_hash = DaProofPolicyBundle::new(reversed_policies).policy_hash;

        assert_eq!(bundle, multilane_da_proof_policy_bundle());
        assert_ne!(bundle.policy_hash, reversed_hash);
    }

    #[test]
    fn genesis_post_topology_builder_requires_full_wrong_ingress_roster() {
        let topology = deterministic_topology(TOTAL_PEERS);
        let transactions = npos_multilane_genesis_post_topology_transactions(&topology);

        assert_eq!(transactions.len(), 1);
        assert_eq!(transactions[0].len(), 12 + TOTAL_PEERS * 5);
        assert_eq!(
            expected_lane_binding_for_peer(0, &topology[0]).peer_id,
            topology[0].to_string()
        );

        let short_topology = deterministic_topology(TOTAL_PEERS - 1);
        let result = panic::catch_unwind(|| {
            npos_multilane_genesis_post_topology_transactions(&short_topology)
        });
        assert!(result.is_err());
    }

    #[test]
    fn genesis_post_topology_builder_is_stable_for_same_wrong_ingress_roster() {
        let topology = deterministic_topology(TOTAL_PEERS);
        let first = npos_multilane_genesis_post_topology_transactions(&topology);
        let second = npos_multilane_genesis_post_topology_transactions(&topology);

        assert_eq!(format!("{first:?}"), format!("{second:?}"));
    }

    #[test]
    fn routing_probe_gas_account_uses_alice_subject() {
        let gas_account = routing_probe_gas_account_id();

        assert_eq!(gas_account, ALICE_ID.clone());
        assert_eq!(
            gas_account.canonical_i105().expect("gas account i105"),
            ALICE_ID.canonical_i105().expect("alice i105")
        );
    }

    #[test]
    fn versioned_signed_transaction_encoder_prefixes_v1_and_roundtrips_payload() {
        let chain_id: ChainId = "cross-dataspace-route-encoder".parse().expect("chain id");
        let transaction = TransactionBuilder::new(
            chain_id,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "wrong ingress route envelope".to_owned(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let adaptive_payload = norito::codec::encode_adaptive(&transaction);

        let encoded = encode_versioned_signed_transaction(&transaction);
        let (decoded, decoded_len) = SignedTransaction::decode_from_slice(&encoded[1..])
            .expect("adaptive signed transaction should decode from raw slice");

        assert_eq!(encoded.first(), Some(&1));
        assert_eq!(encoded.len(), adaptive_payload.len() + 1);
        assert_eq!(&encoded[1..], adaptive_payload.as_slice());
        assert_eq!(decoded_len, adaptive_payload.len());
        assert_eq!(decoded, transaction);
    }

    #[test]
    fn expected_lane_binding_for_peer_is_deterministic() {
        let mut seed = vec![0_u8; 32];
        seed[0] = 0x5A;
        let peer_key_pair = KeyPair::try_from_seed(seed, Algorithm::Ed25519)
            .expect("fixture tx/query routing binding peer key");
        let peer_id = PeerId::new(peer_key_pair.public_key().clone());
        let expected_validator_key =
            KeyPair::try_from_seed(validator_authority_seed(5), Algorithm::Ed25519)
                .expect("fixture tx/query routing validator authority key");

        let binding = expected_lane_binding_for_peer(5, &peer_id);

        assert_eq!(binding.peer_id, peer_id.to_string());
        assert_eq!(
            binding.validator,
            validator_authority_account_for_peer(5).to_string()
        );
        assert_eq!(
            validator_authority_account_for_peer(5),
            AccountId::new(expected_validator_key.public_key().clone())
        );
        assert_eq!(
            validator_authority_account_for_peer(5),
            validator_authority_account_for_peer(5)
        );
        assert_ne!(
            validator_authority_account_for_peer(5),
            validator_authority_account_for_peer(6)
        );
    }

    #[test]
    fn lane_validator_snapshot_filters_active_bindings_and_preserves_total() {
        let body = norito::json!({
            "total": 2,
            "items": [
                {
                    "validator": "validator-a",
                    "peer_id": "peer-a",
                    "status": { "type": "Active" },
                },
                {
                    "validator": "validator-b",
                    "peer_id": "peer-b",
                    "status": { "type": "Pending" },
                },
            ],
        });

        let (total, active) =
            lane_validator_snapshot(&body, "lane validators").expect("lane snapshot should parse");

        assert_eq!(total, 2);
        assert_eq!(active.len(), 1);
        assert!(active.contains(&ExpectedLaneValidatorBinding {
            validator: "validator-a".to_owned(),
            peer_id: "peer-a".to_owned(),
        }));
    }

    #[test]
    fn lane_validator_snapshot_rejects_malformed_payloads() {
        for (body, expected) in [
            (JsonValue::Null, "lane validator response is not an object"),
            (
                norito::json!({ "items": [] }),
                "lane validator response is missing total",
            ),
            (
                norito::json!({ "total": 1 }),
                "lane validator response is missing items",
            ),
            (
                norito::json!({
                    "total": 1,
                    "items": [{ "validator": "validator-a", "peer_id": "peer-a" }],
                }),
                "validator entry missing status.type",
            ),
            (
                norito::json!({
                    "total": 1,
                    "items": [{ "validator": "validator-a", "status": { "type": "Active" } }],
                }),
                "validator entry missing peer_id literal",
            ),
            (
                norito::json!({
                    "total": 1,
                    "items": [7],
                }),
                "validator entry is not an object",
            ),
        ] {
            let err = lane_validator_snapshot(&body, "lane validators")
                .expect_err("malformed lane snapshot should fail");

            assert!(
                err.to_string().contains(expected),
                "expected `{expected}` in `{err}`"
            );
        }
    }

    #[test]
    fn routed_response_context_includes_path_query_and_route_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-iroha-routed-by", HeaderValue::from_static("proxy"));
        headers.insert("x-iroha-route-lane-id", HeaderValue::from_static("2"));
        headers.insert("x-iroha-route-dataspace-id", HeaderValue::from_static("7"));
        let path_segments = vec!["v1".to_owned(), "transactions".to_owned()];
        let query_pairs = vec![
            ("account".to_owned(), "alice".to_owned()),
            ("dataspace".to_owned(), "2".to_owned()),
        ];

        let context = routed_response_context(
            HttpStatusCode::ACCEPTED,
            &headers,
            &path_segments,
            &query_pairs,
        );

        assert_eq!(
            routed_header_string(&headers, "x-iroha-routed-by"),
            Some("proxy".to_owned())
        );
        assert!(context.contains("status=202 Accepted"));
        assert!(context.contains("path=/v1/transactions?account=alice&dataspace=2"));
        assert!(context.contains(r#"routed_by=Some("proxy")"#));
        assert!(context.contains(r#"route_lane_id=Some("2")"#));
        assert!(context.contains(r#"route_dataspace_id=Some("7")"#));
    }

    #[test]
    fn routed_response_context_formats_root_path_without_query_or_headers() {
        let context = routed_response_context(HttpStatusCode::OK, &HeaderMap::new(), &[], &[]);

        assert!(context.contains("status=200 OK"));
        assert!(context.contains("path=/"));
        assert!(context.contains("routed_by=None"));
        assert!(context.contains("route_lane_id=None"));
        assert!(context.contains("route_dataspace_id=None"));
    }

    #[test]
    fn routed_response_context_formats_root_path_with_query() {
        let context = routed_response_context(
            HttpStatusCode::BAD_GATEWAY,
            &HeaderMap::new(),
            &[],
            &[("dataspace".to_owned(), DS2_ID_U64.to_string())],
        );

        assert!(context.contains("status=502 Bad Gateway"));
        assert!(context.contains("path=/?dataspace=2"));
    }

    #[test]
    fn routed_header_string_ignores_non_utf8_header_values() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-iroha-route-lane-id",
            HeaderValue::from_bytes(&[0xFF]).expect("binary header value"),
        );

        assert_eq!(
            routed_header_string(&headers, "x-iroha-route-lane-id"),
            None
        );
    }

    #[test]
    fn expect_proxy_route_headers_accepts_exact_lane_dataspace() {
        let response = routed_json_response_with_route(
            Some("proxy"),
            Some(&DS1_LANE_INDEX.to_string()),
            Some(&DS1_ID_U64.to_string()),
        );

        expect_proxy_route_headers(
            &response,
            LaneId::new(DS1_LANE_INDEX),
            DataSpaceId::new(DS1_ID_U64),
            "ds1 routed response",
        )
        .expect("matching route headers should pass");

        assert_ds1_proxy_route_error(
            routed_json_response_with_route(
                Some("proxy"),
                Some(&DS1_LANE_INDEX.to_string()),
                Some(&DS2_ID_U64.to_string()),
            ),
            "ds1 routed response",
            "expected routed dataspace 1",
        );
    }

    #[test]
    fn expect_proxy_route_headers_rejects_missing_proxy_and_wrong_lane() {
        assert_ds1_proxy_route_error(
            routed_json_response_with_route(
                Some("local"),
                Some(&DS1_LANE_INDEX.to_string()),
                Some(&DS1_ID_U64.to_string()),
            ),
            "local response",
            "expected proxied read",
        );
        assert_ds1_proxy_route_error(
            routed_json_response_with_route(
                Some("proxy"),
                Some(&(DS1_LANE_INDEX + 1).to_string()),
                Some(&DS1_ID_U64.to_string()),
            ),
            "wrong lane response",
            "expected routed lane 1",
        );
    }

    #[test]
    fn expect_proxy_route_headers_rejects_missing_lane_or_dataspace() {
        assert_ds1_proxy_route_error(
            routed_json_response_with_route(Some("proxy"), None, Some(&DS1_ID_U64.to_string())),
            "missing lane response",
            "expected routed lane 1",
        );
        assert_ds1_proxy_route_error(
            routed_json_response_with_route(Some("proxy"), Some(&DS1_LANE_INDEX.to_string()), None),
            "missing dataspace response",
            "expected routed dataspace 1",
        );
    }

    #[test]
    fn expect_proxy_fanout_headers_requires_proxy_without_singular_route() {
        let response = routed_json_response_with_route(Some("proxy"), None, None);

        expect_proxy_fanout_headers(&response, "fanout permissions")
            .expect("fanout response without singular route should pass");

        let local_response = routed_json_response_with_route(Some("local"), None, None);
        let err = expect_proxy_fanout_headers(&local_response, "fanout permissions")
            .expect_err("local fanout response should fail for proxy-only helper");
        assert!(err.to_string().contains("expected proxied fanout read"));

        let missing_route_source = routed_json_response_with_route(None, None, None);
        let err = expect_proxy_fanout_headers(&missing_route_source, "fanout permissions")
            .expect_err("missing fanout route source should fail");
        assert!(err.to_string().contains("expected proxied fanout read"));

        let singular_route =
            routed_json_response_with_route(Some("proxy"), Some(&DS1_LANE_INDEX.to_string()), None);
        let err = expect_proxy_fanout_headers(&singular_route, "fanout permissions")
            .expect_err("fanout response with singular route should fail");

        assert!(
            err.to_string()
                .contains("fanout response should not expose singular route lane")
        );

        let singular_dataspace =
            routed_json_response_with_route(Some("proxy"), None, Some(&DS2_ID_U64.to_string()));
        let err = expect_proxy_fanout_headers(&singular_dataspace, "fanout permissions")
            .expect_err("fanout response with singular dataspace should fail");

        assert!(
            err.to_string()
                .contains("fanout response should not expose singular route dataspace")
        );
    }

    #[test]
    fn permission_response_contains_matches_name_and_dataspace_payload() {
        let body = norito::json!({
            "items": [
                {
                    "name": "CanPublishSpaceDirectoryManifest",
                    "payload": { "dataspace": DS2_ID_U64 },
                },
                {
                    "name": "OtherPermission",
                    "payload": { "dataspace": DS1_ID_U64 },
                },
            ],
        });

        assert!(
            permission_response_contains(
                &body,
                "CanPublishSpaceDirectoryManifest",
                |payload| payload.get("dataspace").and_then(JsonValue::as_u64) == Some(DS2_ID_U64),
                "permission response",
            )
            .expect("permission response should decode")
        );
        assert!(
            !permission_response_contains(
                &body,
                "CanPublishSpaceDirectoryManifest",
                |payload| payload.get("dataspace").and_then(JsonValue::as_u64) == Some(DS1_ID_U64),
                "permission response",
            )
            .expect("permission response should decode")
        );

        let err = permission_response_contains(
            &norito::json!({}),
            "CanPublishSpaceDirectoryManifest",
            |_| true,
            "permission response",
        )
        .expect_err("missing permission items should fail");
        assert!(
            err.to_string()
                .contains("permission response missing items array")
        );
    }

    #[test]
    fn permission_response_contains_ignores_wrong_names_and_missing_payloads() {
        let body = norito::json!({
            "items": [
                { "name": "CanPublishSpaceDirectoryManifest" },
                { "name": "OtherPermission", "payload": { "dataspace": DS2_ID_U64 } },
                { "name": DS2_ID_U64, "payload": { "dataspace": DS2_ID_U64 } },
            ],
        });

        assert!(
            !permission_response_contains(
                &body,
                "CanPublishSpaceDirectoryManifest",
                |payload| payload.get("dataspace").and_then(JsonValue::as_u64) == Some(DS2_ID_U64),
                "permission response",
            )
            .expect("permission response should decode")
        );
    }

    #[test]
    fn response_helpers_reject_non_array_collections() {
        let asset_definition_id = ds2_asset_definition_id();

        let permission_err = permission_response_contains(
            &norito::json!({ "items": {} }),
            "CanPublishSpaceDirectoryManifest",
            |_| true,
            "permission response",
        )
        .expect_err("non-array permissions should fail");
        assert!(
            permission_err
                .to_string()
                .contains("permission response missing items array")
        );

        let manifest_err = manifest_response_contains_status(
            &norito::json!({ "manifests": {} }),
            DataSpaceId::new(DS2_ID_U64),
            "Active",
            "manifest response",
        )
        .expect_err("non-array manifests should fail");
        assert!(
            manifest_err
                .to_string()
                .contains("manifest response missing manifests array")
        );

        let assets_err = account_assets_response_contains(
            &norito::json!({ "items": {} }),
            &asset_definition_id,
            "account assets",
        )
        .expect_err("non-array assets should fail");
        assert!(
            assets_err
                .to_string()
                .contains("account assets response missing items array")
        );
    }

    #[test]
    fn manifest_response_helpers_match_dataspace_and_status() {
        let body = norito::json!({
            "manifests": [
                { "dataspace_id": DS1_ID_U64, "status": "Pending" },
                { "dataspace_id": DS2_ID_U64, "status": "Active" },
            ],
        });

        assert!(
            manifest_response_contains_status(
                &body,
                DataSpaceId::new(DS2_ID_U64),
                "Active",
                "manifest response",
            )
            .expect("manifest response should decode")
        );
        assert!(
            !manifest_response_contains_status(
                &body,
                DataSpaceId::new(DS1_ID_U64),
                "Active",
                "manifest response",
            )
            .expect("manifest response should decode")
        );
        assert!(
            manifest_response_contains_dataspace(
                &body,
                DataSpaceId::new(DS1_ID_U64),
                "manifest response",
            )
            .expect("manifest response should decode")
        );

        let err = manifest_response_contains_dataspace(
            &norito::json!({}),
            DataSpaceId::new(DS1_ID_U64),
            "manifest response",
        )
        .expect_err("missing manifest array should fail");
        assert!(
            err.to_string()
                .contains("manifest response missing manifests array")
        );
    }

    #[test]
    fn manifest_response_contains_status_requires_manifest_array() {
        let err = manifest_response_contains_status(
            &norito::json!({ "items": [] }),
            DataSpaceId::new(DS2_ID_U64),
            "Active",
            "manifest response",
        )
        .expect_err("missing manifest array should fail");

        assert!(
            err.to_string()
                .contains("manifest response missing manifests array")
        );
    }

    #[test]
    fn manifest_response_contains_dataspace_ignores_missing_or_non_numeric_ids() {
        let body = norito::json!({
            "manifests": [
                { "dataspace_id": "2", "status": "Active" },
                { "status": "Active" },
            ],
        });

        assert!(
            !manifest_response_contains_dataspace(
                &body,
                DataSpaceId::new(DS2_ID_U64),
                "manifest response",
            )
            .expect("manifest response should decode")
        );
    }

    #[test]
    fn manifest_response_contains_status_ignores_missing_or_non_string_statuses() {
        let body = norito::json!({
            "manifests": [
                { "dataspace_id": DS2_ID_U64, "status": true },
                { "dataspace_id": DS2_ID_U64 },
                { "dataspace_id": DS1_ID_U64, "status": "Active" },
            ],
        });

        assert!(
            !manifest_response_contains_status(
                &body,
                DataSpaceId::new(DS2_ID_U64),
                "Active",
                "manifest response",
            )
            .expect("manifest response should decode")
        );
    }

    #[test]
    fn account_assets_response_contains_matches_asset_definition_literal() {
        let asset_definition_id = ds2_asset_definition_id();
        let asset_literal = asset_definition_id.to_string();
        let other_asset_literal = AssetDefinitionId::new(
            DomainId::try_new("nexus", "universal").expect("asset domain"),
            "othercoin".parse().expect("asset name"),
        )
        .to_string();
        let body = norito::json!({
            "items": [
                { "asset": asset_literal },
            ],
        });
        let other_body = norito::json!({
            "items": [
                { "asset": other_asset_literal },
            ],
        });

        assert!(
            account_assets_response_contains(&body, &asset_definition_id, "account assets")
                .expect("account assets response should decode")
        );
        assert!(
            !account_assets_response_contains(&other_body, &asset_definition_id, "account assets")
                .expect("account assets response should decode")
        );

        let err =
            account_assets_response_contains(&norito::json!({}), &asset_definition_id, "assets")
                .expect_err("missing account assets items should fail");
        assert!(
            err.to_string()
                .contains("account assets response missing items array")
        );
    }

    #[test]
    fn account_assets_response_contains_ignores_non_string_assets() {
        let asset_definition_id = ds2_asset_definition_id();
        let asset_literal = asset_definition_id.to_string();
        let body = norito::json!({
            "items": [
                { "asset": DS2_ID_U64 },
                { "not_asset": asset_literal },
            ],
        });

        assert!(
            !account_assets_response_contains(&body, &asset_definition_id, "account assets")
                .expect("account assets response should decode")
        );
    }

    #[test]
    fn account_assets_response_contains_requires_exact_asset_literal() {
        let asset_definition_id = ds2_asset_definition_id();
        let asset_literal = format!("{}#dataspace:{}", asset_definition_id, DS2_ID_U64);
        let body = norito::json!({
            "items": [
                { "asset": asset_literal },
            ],
        });

        assert!(
            !account_assets_response_contains(&body, &asset_definition_id, "account assets")
                .expect("account assets response should decode")
        );
    }

    #[test]
    fn routed_json_empty_body_is_transient_for_empty_timeout_statuses() {
        for status in [
            HttpStatusCode::REQUEST_TIMEOUT,
            HttpStatusCode::BAD_GATEWAY,
            HttpStatusCode::SERVICE_UNAVAILABLE,
            HttpStatusCode::GATEWAY_TIMEOUT,
        ] {
            assert!(routed_json_empty_body_is_transient(status, b""));
        }
    }

    #[test]
    fn routed_json_empty_body_is_not_transient_for_non_empty_or_success_statuses() {
        assert!(!routed_json_empty_body_is_transient(
            HttpStatusCode::REQUEST_TIMEOUT,
            br#"{"error":"timeout"}"#
        ));
        assert!(!routed_json_empty_body_is_transient(
            HttpStatusCode::OK,
            b""
        ));
    }

    #[test]
    fn routed_json_response_is_transient_only_for_empty_retryable_routed_failures() {
        let response = routed_json_response(HttpStatusCode::BAD_GATEWAY, JsonValue::Null, "");

        assert!(routed_json_response_is_transient(&response));
    }

    #[test]
    fn routed_json_response_is_not_transient_after_json_body_decodes() {
        let body_text = r#"{"error":"route_unavailable"}"#;
        let response = routed_json_response(
            HttpStatusCode::SERVICE_UNAVAILABLE,
            norito::json::from_str(body_text).expect("decode test JSON"),
            body_text,
        );

        assert!(!routed_json_response_is_transient(&response));
    }

    #[test]
    fn routed_json_response_is_not_transient_for_non_retryable_empty_statuses() {
        let response = routed_json_response(HttpStatusCode::NOT_FOUND, JsonValue::Null, "");

        assert!(!routed_json_response_is_transient(&response));
    }

    #[test]
    fn routed_json_response_is_not_transient_when_null_body_text_is_non_empty() {
        let response =
            routed_json_response(HttpStatusCode::GATEWAY_TIMEOUT, JsonValue::Null, "timeout");

        assert!(!routed_json_response_is_transient(&response));
    }

    #[test]
    fn routed_submit_response_is_transient_for_route_unavailable() {
        assert_submit_transient(
            r#"{"error":"route_unavailable"}"#,
            Some("proxy"),
            None,
            None,
            true,
        );
    }

    #[test]
    fn routed_submit_response_is_not_transient_for_other_not_found() {
        assert_submit_transient(r#"{"error":"missing"}"#, Some("proxy"), None, None, false);
    }

    #[test]
    fn routed_submit_response_is_transient_for_empty_proxy_not_found() {
        assert_submit_transient(
            "",
            Some("proxy"),
            Some(DS2_LANE_INDEX),
            Some(DS2_ID_U64),
            true,
        );
    }

    #[test]
    fn routed_submit_response_is_transient_for_unmarked_empty_not_found() {
        assert_submit_transient("", None, None, None, true);
    }
}
