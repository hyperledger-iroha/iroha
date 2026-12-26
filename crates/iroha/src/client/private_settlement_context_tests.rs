//! Bounded async context transport returns data only; finality authority remains separate.
use super::*;
use crate::{
    client::evidence_http_tests::{client_with_base_url, mark_data_model_compatible},
    http::{HttpTransport, TransportFuture, TransportRequest},
    http_default::DefaultHttpTransport,
};
use iroha_data_model::nexus::{
    PrivateSettlementContextRequestV1, PrivateSettlementContextsProofV1, PrivateSettlementPoolKeyV1,
};
use iroha_test_samples::private_settlement::context_fixture;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
#[derive(Debug)]
struct Transport {
    responses: Mutex<VecDeque<http::Response<Vec<u8>>>>,
    requests: Mutex<Vec<TransportRequest>>,
}
impl HttpTransport for Transport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<http::Response<Vec<u8>>> {
        panic!("context must use async transport")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| eyre::eyre!("unexpected read"))
        })
    }
}
#[tokio::test(flavor = "current_thread")]
async fn account_context_transport_binds_exact_selector_and_enforces_codec_status_and_bound() {
    let client = client_with_base_url("http://context.invalid/provider/".parse().unwrap());
    let proof = context_fixture(client.network_id(), client.account());
    let key = PrivateSettlementPoolKeyV1 {
        route: proof.pool.pool.route,
        pool_id: proof.pool.pool.pool_id,
    };
    let selectors = PrivateSettlementContextRequestV1 { pools: vec![key] };
    let proof = PrivateSettlementContextsProofV1 {
        contexts: vec![proof],
    };
    for (status, media, trailing, success) in [
        (200, "application/x-norito", false, true),
        (202, "application/x-norito", false, false),
        (503, "text/plain", false, false),
        (200, "application/json", false, false),
        (200, "application/x-norito", true, false),
    ] {
        let mut body = norito::encode_canonical(&proof).unwrap();
        if trailing {
            body.push(0);
        }
        if status == 503 {
            body = b"private response canary".to_vec();
        }
        let transport = Arc::new(Transport {
            responses: Mutex::new(VecDeque::from([http::Response::builder()
                .status(status)
                .header("content-type", media)
                .body(body)
                .unwrap()])),
            requests: Mutex::new(Vec::new()),
        });
        let client = client
            .clone()
            .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
        mark_data_model_compatible(&client);
        let result = client
            .account_client()
            .unwrap()
            .get_private_settlement_context_async(NonZeroU64::new(2).unwrap(), selectors.clone())
            .await;
        assert_eq!(result.is_ok(), success);
        if success {
            assert_eq!(
                result.unwrap(),
                proof,
                "transport must not silently replace selected originals"
            );
        } else if status != 200 {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<NativeReadHttpError>()
                    .unwrap()
                    .status(),
                status
            );
            assert!(!format!("{error:?}").contains("private response canary"));
        } else {
            assert!(!result.unwrap_err().is::<NativeReadHttpError>());
        }
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, http::Method::POST);
        assert_eq!(
            request.url.path(),
            "/provider/v1/nexus/private-settlements/context/2"
        );
        assert_eq!(request.body, norito::encode_canonical(&selectors).unwrap());
        assert_eq!(
            request.max_response_bytes,
            iroha_data_model::sumeragi_finality::MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
        );
        for name in [
            "x-iroha-account",
            "x-iroha-signature",
            "x-iroha-timestamp-ms",
            "x-iroha-nonce",
        ] {
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(actual, value)| actual.as_str().eq_ignore_ascii_case(name)
                        && !value.is_empty())
            );
        }
    }
}
#[tokio::test(flavor = "current_thread")]
async fn account_context_genesis_selector_never_reaches_transport() {
    let transport = Arc::new(Transport {
        responses: Mutex::new(VecDeque::new()),
        requests: Mutex::new(Vec::new()),
    });
    let client = client_with_base_url("http://context.invalid/".parse().unwrap())
        .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
    let proof = context_fixture(client.network_id(), client.account());
    let key = PrivateSettlementPoolKeyV1 {
        route: proof.pool.pool.route,
        pool_id: proof.pool.pool.pool_id,
    };
    assert!(
        client
            .account_client()
            .unwrap()
            .get_private_settlement_context_async(
                NonZeroU64::new(1).unwrap(),
                PrivateSettlementContextRequestV1 { pools: vec![key] }
            )
            .await
            .is_err()
    );
    assert!(transport.requests.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn account_finality_transport_preserves_exact_height_scope_and_codec_checks() {
    use iroha_data_model::{
        block::{CommitCertificate, consensus::SumeragiRootScope, decode_framed_signed_block},
        sumeragi_finality::{
            CertifiedResultScope, CertifiedResultV1, SccpFinalityHeaderV1,
            certified_result::FLAG_ACTIVE, context_committee_root,
        },
        testing::native_finality::NativeFinalityFixture,
    };
    let native = NativeFinalityFixture::start("account-finality-delegate");
    let proof = native.genesis_proof().clone();
    // This result-only genesis variant tests the structural scope gate. It is
    // synthetic execution data, not authenticated genesis execution or authority.
    let mut active_block = decode_framed_signed_block(&proof.block_wire).unwrap();
    let certificate = active_block.commit_certificate().unwrap();
    let result = CertifiedResultV1::decode(
        certificate.result_preimage(),
        CertifiedResultScope::TairaGlobal,
    )
    .unwrap();
    let mut fields = result.header().fields();
    fields.flags = FLAG_ACTIVE;
    fields.generation = 1;
    fields.committee_root = context_committee_root(&result.commitment().schedule.current).unwrap();
    let active_result = CertifiedResultV1::new(
        SccpFinalityHeaderV1::from_fields(&fields).unwrap(),
        result.commitment().clone(),
        CertifiedResultScope::TairaGlobal,
    )
    .unwrap();
    let active_certificate = CommitCertificate::from_untrusted_parts(
        certificate.consensus_header().to_vec(),
        certificate.commit_qc().to_vec(),
        active_result.preimage().unwrap(),
        certificate.availability().to_vec(),
    );
    active_block.set_commit_certificate(Some(active_certificate));
    let mut active_proof = proof.clone();
    active_proof.block_wire = active_block.encode_wire().unwrap();
    let mut client = client_with_base_url("http://context.invalid/provider/".parse().unwrap());
    client.chain = native.chain_id().parse().unwrap();
    client.network_id = NetworkId::from_genesis_hash(proof.block_header.hash());
    let private_scope = SumeragiRootScope::Dataspace {
        parent_network_id: client.network_id,
        dataspace_id: iroha_model_base::topology::DataSpaceId::new(71),
    };
    for (case, response_proof, height, scope, media, success) in [
        (
            "inactive global",
            &proof,
            1,
            SumeragiRootScope::Global,
            "application/x-norito",
            true,
        ),
        (
            "wrong height",
            &proof,
            2,
            SumeragiRootScope::Global,
            "application/x-norito",
            false,
        ),
        (
            "wrong media type",
            &proof,
            1,
            SumeragiRootScope::Global,
            "application/json",
            false,
        ),
        // Inactive X is structurally valid under either scope; the independent
        // signed-genesis verifier owns exact root identity authentication.
        (
            "inactive private scope",
            &proof,
            1,
            private_scope,
            "application/x-norito",
            true,
        ),
        (
            "active global",
            &active_proof,
            1,
            SumeragiRootScope::Global,
            "application/x-norito",
            true,
        ),
        (
            "active private scope",
            &active_proof,
            1,
            private_scope,
            "application/x-norito",
            false,
        ),
    ] {
        for native_worker in [false, true] {
            let transport = Arc::new(Transport {
                responses: Mutex::new(VecDeque::from([http::Response::builder()
                    .status(200)
                    .header("content-type", media)
                    .body(norito::encode_canonical(response_proof).unwrap())
                    .unwrap()])),
                requests: Mutex::new(Vec::new()),
            });
            let client = client
                .clone()
                .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
            mark_data_model_compatible(&client);
            let result = if native_worker {
                let response = client
                    .account_client()
                    .unwrap()
                    .read_sumeragi_finality_proof_response_async(
                        NonZeroU64::new(height).unwrap(),
                        scope,
                    )
                    .await
                    .unwrap();
                let permit = Arc::new(tokio::sync::Semaphore::new(1))
                    .try_acquire_owned()
                    .unwrap();
                run_native_worker(permit, (), move || response.decode_checked())
                    .await
                    .unwrap()
                    .0
            } else {
                client
                    .account_client()
                    .unwrap()
                    .get_sumeragi_finality_proof_async(NonZeroU64::new(height).unwrap(), scope)
                    .await
            };
            assert_eq!(result.is_ok(), success, "{case}: {result:?}");
            if success {
                assert_eq!(&result.unwrap(), response_proof);
            } else if case == "active private scope" {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("a non-global root carries an active finality header")
                );
            }
            let requests = transport.requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].method, http::Method::GET);
            assert_eq!(
                requests[0].url.path(),
                format!("/provider/v1/bridge/finality/{height}")
            );
            assert_eq!(
                requests[0].max_response_bytes,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES
            );
        }
    }
}

#[test]
fn opaque_finality_response_keeps_original_deadline_before_native_decode() {
    let mut client = client_with_base_url("http://context.invalid/provider/".parse().unwrap());
    client.http_transport = client
        .http_transport
        .with_deadline(std::time::Instant::now());
    let response = SumeragiFinalityProofResponse {
        client: client.clone(),
        response: http::Response::builder()
            .status(200)
            .body(vec![0xff])
            .unwrap(),
        height: NonZeroU64::new(1).unwrap(),
        scope: iroha_data_model::block::consensus::SumeragiRootScope::Global,
    };
    // Changing another client cannot renew the transport owner's original absolute deadline.
    client.http_transport = DefaultHttpTransport::default();
    let error = response.decode_checked().unwrap_err();
    assert!(
        error
            .to_string()
            .contains("activation evidence deadline elapsed")
    );
    assert!(matches!(
        error.downcast_ref::<crate::Error>(),
        Some(crate::Error::Timeout {
            operation: "activation evidence"
        })
    ));
}

#[tokio::test(flavor = "current_thread")]
async fn account_context_capacity_retry_preserves_cut_within_one_deadline() {
    use std::time::Instant;

    use crate::client::{
        evidence_http_tests::assert_single_accept_header,
        tests::assert_canonical_account_signed_request,
    };

    let client = client_with_base_url("http://context.invalid/provider/".parse().unwrap());
    let context = context_fixture(client.network_id(), client.account());
    let selectors = PrivateSettlementContextRequestV1 {
        pools: vec![PrivateSettlementPoolKeyV1 {
            route: context.pool.pool.route,
            pool_id: context.pool.pool.pool_id,
        }],
    };
    let proof = PrivateSettlementContextsProofV1 {
        contexts: vec![context],
    };
    let success = http::Response::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_NORITO)
        .body(norito::encode_canonical(&proof).unwrap())
        .unwrap();
    let budget = Duration::from_secs(10);
    for (status, retry_after, attempts) in [
        (StatusCode::TOO_MANY_REQUESTS, 1, 2),
        (StatusCode::TOO_MANY_REQUESTS, 11, 1),
        (StatusCode::SERVICE_UNAVAILABLE, 1, 2),
        (StatusCode::SERVICE_UNAVAILABLE, 11, 1),
    ] {
        let code = if status == StatusCode::SERVICE_UNAVAILABLE {
            "private_settlement_context_unavailable"
        } else {
            "query_capacity_exceeded"
        };
        let refusal = ErrorEnvelope::new(code, "temporarily unavailable");
        let refusal = refusal.with_details(iroha_torii_shared::ErrorDetails {
            retry_after_seconds: Some(retry_after),
            ..Default::default()
        });
        let refusal = http::Response::builder()
            .status(status)
            .header("x-iroha-reject-code", refusal.code())
            .header("content-type", APPLICATION_NORITO)
            .header("retry-after", retry_after.to_string())
            .body(norito::encode_canonical(&refusal).unwrap())
            .unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&requests);
        let success = success.clone();
        let transport = DefaultHttpTransport::mock(Arc::new(move |request| {
            let mut seen = observed.lock().unwrap();
            seen.push((Instant::now(), request));
            match seen.len() {
                1 => Ok(refusal.clone()),
                2 => Ok(success.clone()),
                _ => panic!("unexpected extra context request"),
            }
        }));
        let client = client
            .clone()
            .with_test_http_transport(transport)
            .with_request_deadline(Instant::now() + budget);
        mark_data_model_compatible(&client);
        let result = client
            .account_client()
            .unwrap()
            .get_private_settlement_context_async(NonZeroU64::new(2).unwrap(), selectors.clone())
            .await;
        let seen = requests.lock().unwrap();
        assert_eq!(seen.len(), attempts);
        for (_, request) in seen.iter() {
            assert_eq!(request.method, http::Method::POST);
            assert_eq!(
                request.url.as_str(),
                "http://context.invalid/provider/v1/nexus/private-settlements/context/2"
            );
            assert_eq!(request.body, norito::encode_canonical(&selectors).unwrap());
            assert_eq!(
                request.max_response_bytes,
                iroha_data_model::sumeragi_finality::MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
            );
            assert!(request.timeout.is_some_and(|t| !t.is_zero() && t <= budget));
            assert_single_accept_header(request, APPLICATION_NORITO);
            assert_canonical_account_signed_request(&client, request);
        }
        if attempts == 2 {
            assert_eq!(result.unwrap(), proof);
            assert!(seen[1].0.duration_since(seen[0].0) >= Duration::from_secs(retry_after));
            assert!(seen[1].1.timeout < seen[0].1.timeout);
            let nonce = |index: usize| {
                seen[index]
                    .1
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(HEADER_NONCE))
                    .unwrap()
                    .1
                    .clone()
            };
            assert_ne!(nonce(0), nonce(1));
        } else {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<NativeReadHttpError>()
                    .unwrap()
                    .status(),
                status.as_u16()
            );
        }
    }
}

#[tokio::test]
async fn account_context_policy_refusal_is_terminal_even_with_time_remaining() {
    let client = client_with_base_url(crate::client::evidence_http_tests::base_url());
    let proof = context_fixture(client.network_id(), client.account());
    let selectors = PrivateSettlementContextRequestV1 {
        pools: vec![PrivateSettlementPoolKeyV1 {
            route: proof.pool.pool.route,
            pool_id: proof.pool.pool.pool_id,
        }],
    };
    let refusal = PrivateSettlementAdmissionError::SponsorQuotaExceeded;
    let response = http::Response::builder()
        .status(429)
        .header("content-type", APPLICATION_NORITO)
        .header("retry-after", "1")
        .body(
            norito::encode_canonical(&ErrorEnvelope::new(refusal.to_string(), "private")).unwrap(),
        )
        .unwrap();
    let transport = Arc::new(Transport {
        responses: Mutex::new(VecDeque::from([response])),
        requests: Mutex::new(Vec::new()),
    });
    let client = client
        .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()))
        .with_request_deadline(std::time::Instant::now() + Duration::from_secs(60));
    mark_data_model_compatible(&client);
    let error = client
        .account_client()
        .unwrap()
        .get_private_settlement_context_async(NonZeroU64::new(2).unwrap(), selectors)
        .await
        .unwrap_err();
    assert_eq!(error.downcast_ref(), Some(&refusal));
    assert_eq!(transport.requests.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn account_context_gateway_refusal_retries_only_the_exact_cut_within_its_deadline() {
    let client = client_with_base_url(crate::client::evidence_http_tests::base_url());
    let proof = context_fixture(client.network_id(), client.account());
    let selectors = PrivateSettlementContextRequestV1 {
        pools: vec![PrivateSettlementPoolKeyV1 {
            route: proof.pool.pool.route,
            pool_id: proof.pool.pool.pool_id,
        }],
    };
    let expected = PrivateSettlementContextsProofV1 {
        contexts: vec![proof],
    };
    let body = norito::encode_canonical(&selectors).unwrap();
    let capacity = "query_capacity_exceeded";
    let ample = Some(Duration::from_secs(60));
    for (code, header, seconds, budget, attempts) in [
        (capacity, capacity, 1, None, 2),
        (capacity, capacity, 1, Some(Duration::from_millis(500)), 1),
        (capacity, capacity, 1, ample, 2),
        (capacity, capacity, 2, ample, 1),
        ("query_validation_failed", capacity, 1, ample, 1),
        (
            capacity,
            "private_settlement_sponsor_quota_exceeded",
            1,
            ample,
            1,
        ),
        (
            "query_validation_failed",
            "query_validation_failed",
            1,
            ample,
            1,
        ),
    ] {
        let envelope =
            ErrorEnvelope::new(code, "busy").with_details(iroha_torii_shared::ErrorDetails {
                retry_after_seconds: Some(seconds),
                ..Default::default()
            });
        let busy = http::Response::builder()
            .status(429)
            .header("content-type", APPLICATION_NORITO)
            .header("x-iroha-reject-code", header)
            .header("retry-after", "1")
            .body(norito::encode_canonical(&envelope).unwrap())
            .unwrap();
        let ready = http::Response::builder()
            .status(200)
            .header("content-type", APPLICATION_NORITO)
            .body(norito::encode_canonical(&expected).unwrap())
            .unwrap();
        let transport = Arc::new(Transport {
            responses: Mutex::new(VecDeque::from([busy, ready])),
            requests: Mutex::new(Vec::new()),
        });
        let mut reader = client
            .clone()
            .with_test_http_transport(DefaultHttpTransport::from_shared(transport.clone()));
        mark_data_model_compatible(&reader);
        if let Some(limit) = budget {
            reader = reader.with_request_deadline(std::time::Instant::now() + limit);
        }
        let result = reader
            .account_client()
            .unwrap()
            .get_private_settlement_context_async(NonZeroU64::new(2).unwrap(), selectors.clone())
            .await;
        if attempts == 2 {
            assert_eq!(result.unwrap(), expected);
        } else {
            assert_eq!(
                result
                    .unwrap_err()
                    .downcast_ref::<NativeReadHttpError>()
                    .unwrap()
                    .status(),
                429
            );
        }
        let requests = transport.requests.lock().unwrap();
        assert_eq!(requests.len(), attempts);
        if attempts == 2 {
            let nonces = requests
                .iter()
                .map(|r| {
                    r.headers
                        .iter()
                        .find(|(name, _)| name.as_str().eq_ignore_ascii_case("x-iroha-nonce"))
                        .map(|(_, value)| value)
                        .unwrap()
                })
                .collect::<Vec<_>>();
            assert_ne!(nonces[0], nonces[1]);
        }
        for r in requests.iter() {
            assert_eq!(r.method, http::Method::POST);
            assert!(r.url.path().ends_with("/private-settlements/context/2"));
            assert_eq!(r.body, body);
        }
    }
}

#[test]
fn context_unavailable_requires_one_consistent_delay_and_shares_the_admission_budget() {
    use private_settlement::admission::AdmissionBudget;
    use std::time::Instant;

    const CODE: &str = "private_settlement_context_unavailable";
    let client = client_with_base_url(crate::client::evidence_http_tests::base_url())
        .with_request_deadline(Instant::now() + Duration::from_secs(30));
    let response = |code: &'static str, seconds: u64| {
        http::Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", APPLICATION_NORITO)
            .header("x-iroha-reject-code", code)
            .header("retry-after", "1")
            .body(
                norito::encode_canonical(&ErrorEnvelope::new(code, "unavailable").with_details(
                    iroha_torii_shared::ErrorDetails {
                        retry_after_seconds: Some(seconds),
                        ..Default::default()
                    },
                ))
                .unwrap(),
            )
            .unwrap()
    };
    let exact = response(CODE, 1);
    let mut budget = AdmissionBudget::new(&client).unwrap();
    let mut invalid = vec![response(CODE, 2), response("other", 1)];
    for name in ["retry-after", "content-type", "x-iroha-reject-code"] {
        let mut missing = exact.clone();
        missing.headers_mut().remove(name);
        invalid.push(missing);
        let mut duplicate = exact.clone();
        duplicate
            .headers_mut()
            .append(name, exact.headers()[name].clone());
        invalid.push(duplicate);
    }
    for delay in ["0", "6", "soon"] {
        let mut bad = response(CODE, delay.parse().unwrap_or(1));
        bad.headers_mut()
            .insert("retry-after", delay.parse().unwrap());
        invalid.push(bad);
    }
    let mut conflict = exact.clone();
    *conflict.status_mut() = StatusCode::CONFLICT;
    invalid.push(conflict);
    let mut mismatch = exact.clone();
    mismatch
        .headers_mut()
        .insert("x-iroha-reject-code", "other".parse().unwrap());
    invalid.push(mismatch);
    let mut corrupt = exact.clone();
    corrupt.body_mut().clear();
    invalid.push(corrupt);
    let mut unrelated = exact.clone();
    *unrelated.body_mut() = norito::encode_canonical(
        &ErrorEnvelope::new(CODE, "unavailable").with_details(iroha_torii_shared::ErrorDetails {
            retry_after_seconds: Some(1),
            reject_code: Some("other".into()),
            ..Default::default()
        }),
    )
    .unwrap();
    invalid.push(unrelated);
    for bad in invalid {
        assert_eq!(budget.context_delay(&bad), None);
    }
    // A 503 from this read route cannot make a state-changing request retryable.
    assert_eq!(budget.delay(&exact).unwrap(), None);
    let one = Some(Duration::from_secs(1));
    assert_eq!(budget.context_delay(&exact), one);
    assert_eq!(
        budget
            .delay(&response("private_settlement_overloaded", 1))
            .unwrap(),
        one
    );
    assert_eq!(budget.context_delay(&exact), None);
    let mut expired = AdmissionBudget::new(&client).unwrap();
    expired.deadline = Some(Instant::now() + Duration::from_millis(500));
    assert_eq!(expired.context_delay(&exact), None);
    expired.deadline = None;
    assert_eq!(expired.context_delay(&exact), None);
}
