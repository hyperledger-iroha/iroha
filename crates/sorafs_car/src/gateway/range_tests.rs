struct RangeEngine {
    body: Vec<u8>,
    content_length: usize,
    fault: &'static str,
    calls: std::sync::atomic::AtomicUsize,
}

impl HttpEngine for RangeEngine {
    fn get(&self, request: HttpRequest) -> HttpFuture {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert!(request.url.path().starts_with("/v1/sorafs/storage/car/"));
        assert_eq!(request.headers["dag-scope"], "block");
        assert_eq!(
            request.headers["range"].to_str().unwrap(),
            format!("bytes=0-{}", self.content_length - 1)
        );
        assert!(request.headers.contains_key(HEADER_SORA_STREAM_TOKEN));
        assert_eq!(request.max_response_bytes, self.body.len());
        let mut headers = HeaderMap::new();
        headers.insert(
            HEADER_SORA_NONCE,
            request.headers[HEADER_SORA_NONCE].clone(),
        );
        headers.insert(
            "content-type",
            HeaderValue::from_static("application/vnd.ipld.car"),
        );
        headers.insert(
            "content-range",
            HeaderValue::from_str(&format!(
                "bytes 0-{}/{}",
                self.content_length - 1,
                self.content_length
            ))
            .unwrap(),
        );
        let mut body = self.body.clone();
        match self.fault {
            "index" => *body.last_mut().unwrap() ^= 1,
            "range" => {
                headers.insert("content-range", HeaderValue::from_static("bytes 0-2/3"));
            }
            "nonce" => {
                headers.append(HEADER_SORA_NONCE, HeaderValue::from_static("duplicate"));
            }
            "" => {}
            _ => unreachable!(),
        }
        Box::pin(async move {
            Ok(HttpResponse {
                status: StatusCode::PARTIAL_CONTENT,
                headers,
                body,
            })
        })
    }
}

#[tokio::test]
async fn gateway_one_authenticated_range_yields_verified_individual_receipts() {
    let payload = sample_payload(ChunkProfile::DEFAULT.max_size * 2 + 17);
    let plan = plan_for_payload(&payload);
    assert!((3..=32).contains(&plan.chunks.len()));
    let mut body = Vec::new();
    crate::CarWriter::new(&plan, &payload)
        .unwrap()
        .write_to(&mut body)
        .unwrap();
    let token = sample_stream_token(
        &manifest_root_cid_for_payload(&payload),
        &provider_id_hex(),
        &chunker_handle(),
        1,
    );
    for fault in ["", "index", "range", "nonce"] {
        let engine = Arc::new(RangeEngine {
            body: body.clone(),
            content_length: payload.len(),
            fault,
            calls: Default::default(),
        });
        let context = GatewayFetchContext::build_with_engine(
            gateway_config(&manifest_id_from_payload(&payload), &chunker_handle()),
            [gateway_provider_input(&token)],
            engine.clone(),
        )
        .unwrap();
        let result = context
            .execute_plan(
                &plan,
                FetchOptions {
                    per_chunk_retry_limit: Some(1),
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(engine.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        if fault.is_empty() {
            let outcome = result.unwrap();
            assert_eq!(outcome.chunk_receipts.len(), plan.chunks.len());
            assert_eq!(outcome.provider_reports[0].successes, plan.chunks.len());
            assert_eq!(outcome.assemble_payload(), payload);
        } else {
            assert!(
                matches!(result, Err(MultiSourceError::ExhaustedRetries { .. })),
                "{fault}"
            );
        }
    }
}

#[tokio::test]
async fn gateway_errors_do_not_retain_reflected_credentials_or_routes() {
    let payload = sample_payload(8192);
    let plan = plan_for_payload(&payload);
    let manifest = manifest_id_from_payload(&payload);
    let token = sample_stream_token(
        &manifest_root_cid_for_payload(&payload),
        &provider_id_hex(),
        &chunker_handle(),
        1,
    );
    let input = gateway_provider_input(&token);
    let secret = input.stream_token_b64.clone();
    let path = format!(
        "/v1/sorafs/storage/chunk/{manifest}/{}",
        hex::encode(plan.chunks[0].digest)
    );
    let response = HttpResponse {
        status: StatusCode::FORBIDDEN,
        headers: HeaderMap::new(),
        body: format!("{path} {secret}").into_bytes(),
    };
    let engine = Arc::new(MockHttpEngine::new(HashMap::from([(
        path.clone(),
        response,
    )])));
    let context = GatewayFetchContext::build_with_engine(
        gateway_config(&manifest, &chunker_handle()),
        [input],
        engine.clone(),
    )
    .unwrap();
    let error = context
        .execute_plan(
            &plan,
            FetchOptions {
                per_chunk_retry_limit: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    let message = format!("{error} {error:?}");
    assert!(message.contains("403"));
    assert!(!message.contains(&path));
    assert!(!message.contains(&secret));
    // The request carries the token itself, marked so that a debug rendering of the
    // request headers shows `Sensitive` in its place.
    let recorded = engine.recorded();
    let headers = &recorded[0].headers;
    assert_eq!(
        headers[HEADER_SORA_STREAM_TOKEN].as_bytes(),
        secret.as_bytes()
    );
    assert!(headers[HEADER_SORA_STREAM_TOKEN].is_sensitive());
    let rendered = format!("{headers:?}");
    assert!(rendered.contains("Sensitive"));
    assert!(!rendered.contains(&secret));
}
