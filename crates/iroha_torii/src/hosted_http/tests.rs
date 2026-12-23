//! Hosted HTTP outcomes and the client affinity key.
//!
//! Tests that need a ledger and a guest are in `tests/lib_runtime_handlers/hosted_http.rs`.

use super::*;

fn assert_failure(failure: HostedHttpFailure, status: StatusCode, code: &str) {
    let context = format!("{failure:?}");
    let response = failure.into_response();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().expect("ASCII header").to_owned())
    };
    assert_eq!(response.status(), status, "{context}");
    assert_eq!(
        header("x-iroha-reject-code").as_deref(),
        Some(code),
        "{context}"
    );
    assert_eq!(header("retry-after"), None, "{context}");
    assert_eq!(
        response.extensions().get::<CommittedTenantResponse>(),
        None,
        "Torii's own failures stay under Torii's error contract"
    );
}

#[test]
fn every_failure_states_whether_the_tenant_may_have_executed_the_request() {
    let message = || "detail".to_owned();
    for (kind, status, code) in [
        (
            SoracloudRuntimeExecutionErrorKind::InvalidRequest,
            StatusCode::BAD_REQUEST,
            "hosted_http_request_invalid",
        ),
        (
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            StatusCode::SERVICE_UNAVAILABLE,
            "hosted_http_not_dispatched",
        ),
        (
            SoracloudRuntimeExecutionErrorKind::Conflict,
            StatusCode::SERVICE_UNAVAILABLE,
            "hosted_http_not_dispatched",
        ),
        (
            SoracloudRuntimeExecutionErrorKind::Internal,
            StatusCode::SERVICE_UNAVAILABLE,
            "hosted_http_not_dispatched",
        ),
    ] {
        assert_failure(
            SoracloudRuntimeExecutionError::new(kind, "detail").into(),
            status,
            code,
        );
    }
    assert_failure(
        HostedHttpFailure::MayHaveExecuted(message()),
        StatusCode::GATEWAY_TIMEOUT,
        "hosted_http_outcome_unknown",
    );
    for (reason, code) in [
        (
            UndeliverableResponse::TooLarge,
            "hosted_http_response_too_large",
        ),
        (
            UndeliverableResponse::StreamThroughPeer,
            "hosted_http_streaming_unsupported",
        ),
        (
            UndeliverableResponse::Invalid,
            "hosted_http_response_invalid",
        ),
    ] {
        assert_failure(
            HostedHttpFailure::Undeliverable(reason),
            StatusCode::BAD_GATEWAY,
            code,
        );
    }
}

#[test]
fn a_declared_affinity_key_overrides_the_client_address() {
    let address = Some(IpAddr::from([198, 51, 100, 7]));
    let mut headers = HeaderMap::new();
    let read = |headers: &HeaderMap| HostedHttpAffinity::from_request(headers, address);
    assert_eq!(read(&headers), Ok(HostedHttpAffinity::Client(address)));

    headers.insert(
        SORACLOUD_AFFINITY_HEADER,
        HeaderValue::from_static("session-7"),
    );
    let declared = HostedHttpAffinity::Declared("session-7".to_owned());
    assert_eq!(read(&headers), Ok(declared.clone()));
    assert_ne!(
        declared.digest("web_portal"),
        HostedHttpAffinity::Client(address).digest("web_portal")
    );
    // An address written into the header is still a different key from the address itself.
    assert_ne!(
        HostedHttpAffinity::Declared("198.51.100.7".to_owned()).digest("web_portal"),
        HostedHttpAffinity::Client(address).digest("web_portal")
    );
}

#[test]
fn a_malformed_or_duplicate_affinity_key_is_refused_instead_of_ignored() {
    for value in [
        String::new(),
        "x".repeat(129),
        "two words".to_owned(),
        "tab\t".to_owned(),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(
            SORACLOUD_AFFINITY_HEADER,
            HeaderValue::from_str(&value).expect("transportable value"),
        );
        assert_failure(
            HostedHttpAffinity::from_request(&headers, None).expect_err("malformed key"),
            StatusCode::BAD_REQUEST,
            "hosted_http_request_invalid",
        );
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        SORACLOUD_AFFINITY_HEADER,
        HeaderValue::from_bytes(b"caf\xc3\xa9").expect("opaque value"),
    );
    assert!(HostedHttpAffinity::from_request(&headers, None).is_err());
    let mut headers = HeaderMap::new();
    for value in ["one", "one"] {
        headers.append(SORACLOUD_AFFINITY_HEADER, HeaderValue::from_static(value));
    }
    assert!(HostedHttpAffinity::from_request(&headers, None).is_err());
}

#[test]
fn affinity_covers_every_slot_and_differs_between_services() {
    let slots = |service: &str| {
        (0..256)
            .map(|index| HostedHttpAffinity::Declared(format!("probe-{index}")).slot(service, 4))
            .collect::<Vec<_>>()
    };
    let portal = slots("web_portal");
    assert_eq!(
        portal
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        (1..=4).collect()
    );
    assert_ne!(portal, slots("other_portal"));
    assert_eq!(
        HostedHttpAffinity::Client(None).slot("web_portal", 0),
        1,
        "a manifest cannot have zero replicas, and the choice must still be defined"
    );
}

#[cfg(feature = "connect")]
mod answers_from_a_peer {
    use iroha_core::torii_proxy::{ToriiProxyHeaderV1, ToriiProxyHttpResponseV1};

    use super::*;

    fn target() -> ResolvedHostedHttpTarget {
        let key =
            iroha_crypto::KeyPair::from_seed(vec![0x54; 32], iroha_crypto::Algorithm::Ed25519);
        ResolvedHostedHttpTarget {
            commitment: hex::encode([0x92; 32]),
            route_match: soracloud::HostedHttpRouteMatch {
                service_name: "web_portal".to_owned(),
                service_version: "2026.02.0".to_owned(),
                process_generation: 1,
                request_path: "/v1/health".to_owned(),
            },
            public_scheme: "https",
            replica_slot: 1,
            assigned_peer_id: iroha_model_base::peer::PeerId::from(key.public_key().clone()),
            local_listen_base_url: None,
            materialized_bundle_hash: Hash::new(b"bundle").to_string(),
        }
    }

    fn field(name: &str, value: &str) -> ToriiProxyHeaderV1 {
        ToriiProxyHeaderV1 {
            name: name.to_owned(),
            value: value.as_bytes().to_vec(),
        }
    }

    fn tenant_answer(target: &ResolvedHostedHttpTarget, status: StatusCode) -> Response {
        let mut response = (status, "body").into_response();
        overwrite_soracloud_served_revision_headers(&mut response, target).expect("stamp");
        response
    }

    fn snapshot(response: &Response) -> ToriiProxyHttpResponseV1 {
        ToriiProxyHttpResponseV1 {
            status_code: response.status().as_u16(),
            headers: response
                .headers()
                .iter()
                .map(|(name, value)| ToriiProxyHeaderV1 {
                    name: name.as_str().to_owned(),
                    value: value.as_bytes().to_vec(),
                })
                .collect(),
            body: b"body".to_vec(),
        }
    }

    #[test]
    fn refusals_are_retryable_only_with_a_code_that_precedes_dispatch() {
        let target = target();
        let refuse = |codes: &[&str]| {
            peer::read_peer_answer(
                ToriiProxyHttpResponseV1 {
                    status_code: 503,
                    headers: codes
                        .iter()
                        .map(|code| field("x-iroha-reject-code", code))
                        .collect(),
                    body: Vec::new(),
                },
                &target,
                &Method::GET,
            )
            .expect_err("a refusal is not a tenant response")
        };
        for code in [
            "hosted_http_not_dispatched",
            "proxy_capacity_exceeded",
            "untrusted_proxy_ingress",
        ] {
            assert_failure(
                refuse(&[code]),
                StatusCode::SERVICE_UNAVAILABLE,
                "hosted_http_not_dispatched",
            );
        }
        // Repeating an invalid request cannot help, wherever it was found to be invalid.
        for code in ["hosted_http_request_invalid", "invalid_proxy_request"] {
            assert_failure(
                refuse(&[code]),
                StatusCode::BAD_REQUEST,
                "hosted_http_request_invalid",
            );
        }
        for (code, status) in [
            (
                "hosted_http_request_too_large",
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
            ("hosted_http_response_too_large", StatusCode::BAD_GATEWAY),
            ("hosted_http_streaming_unsupported", StatusCode::BAD_GATEWAY),
            ("hosted_http_response_invalid", StatusCode::BAD_GATEWAY),
        ] {
            assert_failure(refuse(&[code]), status, code);
        }
        // A deadline, an unknown code, no code, or two codes prove nothing about the tenant.
        for codes in [
            &["proxy_deadline_exceeded"][..],
            &["hosted_http_outcome_unknown"],
            &["a_future_code"],
            &[],
            &["hosted_http_not_dispatched", "hosted_http_not_dispatched"],
        ] {
            assert_failure(
                refuse(codes),
                StatusCode::GATEWAY_TIMEOUT,
                "hosted_http_outcome_unknown",
            );
        }
    }

    #[test]
    fn a_committed_answer_keeps_the_tenants_status_and_loses_platform_headers() {
        let target = target();
        let mut answer = tenant_answer(&target, StatusCode::SERVICE_UNAVAILABLE);
        for (name, value) in [
            ("connection", "x-hop"),
            ("x-hop", "secret"),
            ("x-iroha-reject-code", "hosted_http_not_dispatched"),
            ("retry-after", "7"),
        ] {
            answer
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
        let response = peer::read_peer_answer(snapshot(&answer), &target, &Method::GET)
            .expect("a tenant response");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers()["retry-after"],
            "7",
            "the tenant's own hint"
        );
        for removed in ["connection", "x-hop", "x-iroha-reject-code"] {
            assert!(!response.headers().contains_key(removed), "{removed}");
        }
        assert_eq!(
            response.headers()[iroha_torii_shared::SORACLOUD_SERVED_SERVICE_NAME_HEADER],
            "web_portal"
        );
    }

    #[test]
    fn the_length_of_an_answer_is_the_length_of_its_body() {
        let target = target();
        for claimed in ["1", "4", "4000"] {
            let mut answer = tenant_answer(&target, StatusCode::OK);
            answer
                .headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from_static(claimed));
            let length = |method: &Method| {
                let response = peer::read_peer_answer(snapshot(&answer), &target, method)
                    .expect("a tenant response");
                (
                    response.headers()[header::CONTENT_LENGTH].clone(),
                    response.body().size_hint().exact(),
                )
            };
            assert_eq!(length(&Method::GET), (HeaderValue::from(4), Some(4)));
            // Only a `HEAD` answer describes a body that does not follow.
            assert_eq!(
                length(&Method::HEAD),
                (HeaderValue::from_static(claimed), Some(0))
            );
        }
    }

    #[test]
    fn an_answer_without_a_known_length_does_not_state_one() {
        let target = target();
        for (method, status, claimed) in [
            (Method::HEAD, StatusCode::OK, None),
            (Method::HEAD, StatusCode::NOT_MODIFIED, Some("4")),
            (Method::GET, StatusCode::NOT_MODIFIED, Some("4")),
            (Method::GET, StatusCode::NO_CONTENT, Some("4")),
        ] {
            let mut answer = tenant_answer(&target, status);
            answer.headers_mut().remove(header::CONTENT_LENGTH);
            if let Some(claimed) = claimed {
                answer
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, HeaderValue::from_static(claimed));
            }
            let response = peer::read_peer_answer(snapshot(&answer), &target, &method)
                .expect("a tenant response");
            assert_eq!(
                response.headers().get(header::CONTENT_LENGTH),
                None,
                "{method} {status}"
            );
            // The router would otherwise state the exact length of an empty body, which is zero.
            assert_eq!(
                response.body().size_hint().exact(),
                None,
                "{method} {status}"
            );
        }
    }

    #[test]
    fn an_informational_status_is_not_an_answer() {
        let target = target();
        for status in [StatusCode::SWITCHING_PROTOCOLS, StatusCode::EARLY_HINTS] {
            let answer = tenant_answer(&target, status);
            assert_failure(
                peer::read_peer_answer(snapshot(&answer), &target, &Method::GET)
                    .expect_err("not a final status"),
                StatusCode::BAD_GATEWAY,
                "hosted_http_response_invalid",
            );
        }
    }

    #[test]
    fn a_host_is_one_name_with_an_optional_port() {
        let host = |values: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for value in values {
                headers.append(header::HOST, HeaderValue::from_static(value));
            }
            public_authority(&headers)
        };
        assert_eq!(host(&[]), Ok(None));
        for accepted in [
            "app.example",
            "app.example:8443",
            "192.0.2.1:80",
            "[::1]:80",
        ] {
            assert_eq!(
                host(&[accepted]),
                Ok(Some(HeaderValue::from_static(accepted)))
            );
        }
        for refused in [
            &["app.example:x@evil.test"][..],
            &["app.example:80@evil.test"],
            &["app.example@app.example"],
            &["app.example:"],
            &["app.example:port"],
            &["app.example:70000"],
            &["app.example/path"],
            &[""],
            &["app.example", "app.example"],
        ] {
            assert_failure(
                host(refused).expect_err("not a host"),
                StatusCode::BAD_REQUEST,
                "hosted_http_request_invalid",
            );
        }
    }

    #[test]
    fn an_answer_for_another_target_has_an_unknown_outcome() {
        let target = target();
        let answer = tenant_answer(&target, StatusCode::OK);
        let mut other = target.clone();
        other.commitment = hex::encode([0x83; 32]);
        let mut duplicate = snapshot(&answer);
        duplicate
            .headers
            .push(field(HOSTED_HTTP_TARGET_HEADER, &target.commitment));
        for (snapshot, target) in [(snapshot(&answer), &other), (duplicate, &target)] {
            assert_failure(
                peer::read_peer_answer(snapshot, target, &Method::GET)
                    .expect_err("unproven answer"),
                StatusCode::GATEWAY_TIMEOUT,
                "hosted_http_outcome_unknown",
            );
        }
    }
}
