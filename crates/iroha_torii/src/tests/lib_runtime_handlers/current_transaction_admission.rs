#[cfg(feature = "connect")]
async fn current_admission_http(
    app: SharedAppState,
    transaction: &SignedTransaction,
    endpoint: &str,
) -> Response {
    use iroha_version::codec::EncodeVersioned as _;
    let body = if endpoint == route_catalog::pipeline::TRANSACTIONS_BATCH.path() {
        norito::to_bytes(&vec![transaction.encode_versioned()]).unwrap()
    } else if endpoint == route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path() {
        TransactionEntrypoint::External(transaction.clone()).encode_versioned()
    } else {
        transaction.encode_versioned()
    };
    current_admission_http_body(app, endpoint, body).await
}

/// Send an encoded request through the same handler and extractors for every batch size.
#[cfg(feature = "connect")]
async fn current_admission_http_body(
    app: SharedAppState,
    endpoint: &str,
    body: Vec<u8>,
) -> Response {
    use tower::ServiceExt as _;
    let router = axum::Router::new()
        .route(
            route_catalog::pipeline::TRANSACTION.path(),
            axum::routing::post(super::handler_post_transaction),
        )
        .route(
            route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path(),
            axum::routing::post(super::handler_post_transaction_entrypoint),
        )
        .route(
            route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
            axum::routing::post(super::handler_post_transactions_batch),
        )
        .with_state(app);
    router
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(endpoint)
                .header(
                    axum::http::header::CONTENT_TYPE,
                    crate::utils::NORITO_MIME_TYPE,
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[cfg(feature = "connect")]
async fn assert_unsupported_current_admission(response: Response) {
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        torii_response_header(&response, "x-iroha-reject-code"),
        Some("unsupported_transaction_admission")
    );
    for header in [
        "x-iroha-transactions-accepted",
        "x-iroha-route",
        "preference-applied",
    ] {
        assert!(
            response.headers().get(header).is_none(),
            "rejection cannot contain {header}"
        );
    }
    let is_json = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let envelope: iroha_torii_shared::ErrorEnvelope = if is_json {
        norito::json::from_slice(&bytes).unwrap()
    } else {
        norito::decode_from_bytes(&bytes).unwrap()
    };
    assert_eq!(envelope.code, "unsupported_transaction_admission");
}

/// The status, reject code and error envelope message of a refused current admission.
#[cfg(feature = "connect")]
async fn current_admission_refusal(response: Response) -> (StatusCode, Option<String>, String) {
    let status = response.status();
    let code = torii_response_header(&response, "x-iroha-reject-code").map(str::to_owned);
    let is_json = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let envelope: iroha_torii_shared::ErrorEnvelope = if is_json {
        norito::json::from_slice(&bytes).unwrap()
    } else {
        norito::decode_from_bytes(&bytes).unwrap()
    };
    assert_eq!(
        Some(&envelope.code),
        code.as_ref(),
        "the header names the envelope code"
    );
    (status, code, envelope.message)
}

/// Work on a submitted envelope across Torii's blocking workers (specification section 9.4).
#[cfg(feature = "connect")]
pub(crate) mod current_http_admission_work {
    use super::*;
    use iroha_core::{
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        tx::{SignatureRejectionCode, admission_work::Watch},
    };
    use iroha_data_model::{
        isi::privacy::SchedulePrivacyConsensusPolicyUpdateV1,
        parameter::system::{
            BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES, SumeragiParameter, TransactionParameter,
            resource_coherence::maximal_action_transaction_bytes,
        },
        privacy::PrivacyConsensusLimitsV1,
        transaction::signed::identity_probe,
    };
    use iroha_version::codec::EncodeVersioned as _;

    /// A committed 1 MiB limit leaves room for the outer framing under Axum's body cap.
    const LIMIT: u32 = 1024 * 1024;

    /// Install the transaction and block limits in the signed genesis. As in Core's
    /// resource contract tests, one maximal privacy action and its signer must fit at
    /// height two. Keep the genesis signing policy and leave the denied key unregistered.
    pub(crate) fn bounded_app(control: &KeyPair, oversized: &KeyPair) -> SharedAppState {
        let accounts = [control, oversized]
            .map(|key| AccountId::new(key.public_key().clone()))
            .map(|id| Account::new(id.clone()).build(&id));
        let mut world = World::with([], accounts, []);
        for key in [control, oversized] {
            let id = AccountId::new(key.public_key().clone());
            crate::test_utils::record_draft_controller(&mut world, &id, key);
        }
        let mut config = TestChainConfig::new(world, 1_000);
        let signatures = NonZeroU64::MIN;
        let context = maximal_action_transaction_bytes(0, signatures).unwrap();
        let action = u32::try_from(u64::from(LIMIT) - context).unwrap();
        config.genesis_parameters.extend([
            Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(u64::from(LIMIT)).unwrap(),
            )),
            Parameter::Transaction(TransactionParameter::MaxSignatures(signatures)),
            Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
                NonZeroU32::new(BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES + LIMIT).unwrap(),
            )),
        ]);
        config.genesis_instructions.push(
            SchedulePrivacyConsensusPolicyUpdateV1::new(
                2,
                PrivacyConsensusLimitsV1 {
                    max_proof_bytes_per_action: action,
                    max_action_bytes: action,
                    max_privacy_bytes_per_transaction: LIMIT,
                    max_privacy_bytes_per_block: LIMIT,
                    ..PrivacyConsensusLimitsV1::taira_default()
                },
            )
            .into(),
        );
        let prepared = CertifiedTestChain::prepare(config).expect("prepare bounded genesis");
        let validator = prepared.validator_keys[0].clone();
        let mut chain =
            CertifiedTestChain::from_prepared(prepared).expect("execute bounded genesis");
        assert!(chain.commit_at(2_000, Vec::new()).is_empty());
        let app = native_ingress_app_from_chain_for_test(&chain, validator);
        {
            let parameters = app.state.transaction_admission_parameters();
            assert_eq!(
                parameters.transaction().max_tx_bytes().get(),
                u64::from(LIMIT)
            );
            let policy = parameters.require_crypto_policy().unwrap();
            assert!(policy.allows(Algorithm::Ed25519));
            assert!(!policy.allows(Algorithm::MlDsa));
        }
        app
    }

    /// Give every input a real metadata value for the depth parser to traverse.
    fn signed(app: &SharedAppState, key: &KeyPair, message_len: usize) -> SignedTransaction {
        let mut metadata = iroha_model_base::metadata::Metadata::default();
        metadata.insert(
            "depth".parse().unwrap(),
            Json::from_str_norito("[[1]]").unwrap(),
        );
        TransactionBuilder::new(
            *app.state.network_id_ref(),
            AccountId::new(key.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([Log::new(Level::INFO, "x".repeat(message_len))])
        .sign(key.private_key())
    }

    /// The bare entrypoint path hashes the admitted intent directly. Single and batch
    /// admission derive the same identity through Core's prepared metadata.
    fn assert_control(endpoint: &str, watch: &Watch, raw: &identity_probe::Watch) {
        let work = watch.work();
        let prepared =
            usize::from(endpoint != route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path());
        assert_eq!(
            (
                work.identity_hashes,
                work.json_traversals,
                work.evidence_lookups
            ),
            (prepared, 1, 0),
            "{endpoint}: {work:?}"
        );
        assert!(
            raw.hashes() > 0,
            "{endpoint}: control requests its identity"
        );
        assert!(
            raw.computations() > 0,
            "{endpoint}: control derives its identity"
        );
    }

    /// Each refusal gets a separate request because batch authentication stops at
    /// the first failure. An admitted prefix exercises batch preparation in both runs.
    async fn check_handler(endpoint: &str) {
        // Fresh authorities isolate both process-wide watches under the parallel runner.
        let control_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let oversized_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let denied_key = KeyPair::try_random_with_algorithm(Algorithm::MlDsa).unwrap();
        let app = bounded_app(&control_key, &oversized_key);
        let control = signed(&app, &control_key, 16);
        let denied = signed(&app, &denied_key, 16);
        let target = usize::try_from(LIMIT).unwrap() + 1;
        assert!(denied.canonical_frame_len().unwrap() < target);
        denied
            .bound_authority_witness()
            .expect("bound ML-DSA witness");
        let probe = signed(&app, &oversized_key, target);
        let overhead = probe.canonical_frame_len().unwrap() - target;
        let oversized = signed(&app, &oversized_key, target - overhead);
        assert_eq!(oversized.canonical_frame_len().unwrap(), target);

        let batch = endpoint == route_catalog::pipeline::TRANSACTIONS_BATCH.path();
        for (candidate, code) in [
            (&oversized, "transaction_rejected"),
            (
                &denied,
                SignatureRejectionCode::AlgorithmNotPermitted.as_str(),
            ),
        ] {
            let watch = Watch::new(candidate.authority());
            let raw = identity_probe::Watch::new(candidate.authority());
            let response = if batch {
                let body = norito::to_bytes(&vec![
                    control.encode_versioned(),
                    candidate.encode_versioned(),
                ])
                .unwrap();
                let prefix = Watch::new(control.authority());
                let prefix_raw = identity_probe::Watch::new(control.authority());
                let response = current_admission_http_body(app.clone(), endpoint, body).await;
                assert_control(endpoint, &prefix, &prefix_raw);
                response
            } else {
                current_admission_http(app.clone(), candidate, endpoint).await
            };
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{endpoint} {code}"
            );
            assert_eq!(
                torii_response_header(&response, "x-iroha-reject-code"),
                Some(code),
                "{endpoint}"
            );
            if code == "transaction_rejected" {
                let (_, _, message) = current_admission_refusal(response).await;
                assert_eq!(
                    message,
                    format!(
                        "failed to accept transaction: Transaction size {target} bytes exceeds limit {LIMIT} bytes"
                    ),
                    "{endpoint}"
                );
            }
            let work = watch.work();
            assert_eq!(
                (
                    work.identity_hashes,
                    work.json_traversals,
                    work.evidence_lookups
                ),
                (0, 0, 0),
                "{endpoint} {code}: {work:?}"
            );
            assert_eq!(raw.hashes(), 0, "{endpoint} {code}: even memo hits count");
            assert_eq!(raw.computations(), 0, "{endpoint} {code}");
            assert_eq!(app.queue.active_len(), 0, "{endpoint} {code}");
        }

        let watch = Watch::new(control.authority());
        let raw = identity_probe::Watch::new(control.authority());
        let response = current_admission_http(app.clone(), &control, endpoint).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED, "{endpoint}");
        assert_control(endpoint, &watch, &raw);
        assert_eq!(app.queue.active_len(), 1, "{endpoint}");
    }

    /// Neither form of a single submission may derive identities before L and A.
    #[tokio::test]
    async fn single_and_entrypoint_gate_before_derivation() {
        check_handler(route_catalog::pipeline::TRANSACTION.path()).await;
        check_handler(route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path()).await;
    }

    /// A valid prefix never licenses deriving the refused input's identities.
    #[tokio::test]
    async fn batch_gates_each_input_before_derivation() {
        check_handler(route_catalog::pipeline::TRANSACTIONS_BATCH.path()).await;
    }
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn current_http_admission_retains_exact_canonical_input_in_local_custody() {
    use iroha_version::codec::EncodeVersioned as _;
    for endpoint in [
        route_catalog::pipeline::TRANSACTION.path(),
        route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path(),
        route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
    ] {
        let (app, key, _, _) = lifecycle_ordinary_fixture(true);
        let transaction = lifecycle_ordinary_transaction(
            &app,
            &key,
            vec![Log::new(Level::INFO, "current admission control".to_owned()).into()],
        );
        assert!(lifecycle_pending_wire(&app).is_empty());
        let response = current_admission_http(app.clone(), &transaction, endpoint).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(app.queue.active_len(), 1);
        assert_eq!(
            lifecycle_pending_wire(&app),
            vec![TransactionEntrypoint::External(transaction.clone()).encode_versioned()]
        );
        assert!(
            !app.state
                .has_committed_entrypoint(transaction.hash_as_entrypoint())
        );
    }
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn current_http_admission_refuses_a_forged_witness_before_local_custody() {
    // Every transaction route (single, entrypoint, batch with its Ed25519 batch
    // precheck) refuses the forgery input at the witness binding (section 5.3, W4),
    // although its signature verifies under the carried key, and leaves every custody
    // this harness can observe untouched (review round 3B, F2): the queue and its pending
    // wire, the batch precheck's Ed25519 evidence writer, the pipeline status cache and the
    // proxy forwarder. Torii hands nothing to gossip itself: gossip takes its inputs from
    // the queue, which stays empty; no gossiper runs in this harness.
    for endpoint in [
        route_catalog::pipeline::TRANSACTION.path(),
        route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path(),
        route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
    ] {
        let (app, key, _, _) = lifecycle_ordinary_fixture(true);
        let victim = lifecycle_ordinary_transaction(
            &app,
            &key,
            vec![Log::new(Level::INFO, "forged witness".to_owned()).into()],
        );
        let attacker =
            checked_torii_test_ed25519_keypair(0xD6, "current admission forged witness attacker");
        let forged = crate::forged_witness_transaction_for_test(&victim, &attacker);
        let proxy_sequence = app
            .torii_proxy_sequence
            .load(std::sync::atomic::Ordering::Relaxed);
        let response = current_admission_http(app.clone(), &forged, endpoint).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{endpoint}");
        assert_eq!(
            torii_response_header(&response, "x-iroha-reject-code"),
            Some(iroha_core::tx::SignatureRejectionCode::AuthorityWitnessMismatch.as_str()),
            "{endpoint}"
        );
        assert_eq!(app.queue.active_len(), 0, "{endpoint}");
        assert!(lifecycle_pending_wire(&app).is_empty(), "{endpoint}");
        assert!(
            !crate::ed25519_evidence_issued_for_test(&app.state, &forged),
            "{endpoint}: no evidence for the forged signature"
        );
        // The status cache is keyed by the payload hash, which the forgery shares with
        // the victim: neither may gain an entry.
        assert_eq!(forged.hash(), victim.hash());
        assert!(
            app.pipeline_status_cache.lookup(&forged.hash()).is_none(),
            "{endpoint}: no pipeline status"
        );
        assert_eq!(
            app.torii_proxy_sequence
                .load(std::sync::atomic::Ordering::Relaxed),
            proxy_sequence,
            "{endpoint}: no proxy request was created"
        );
        assert!(
            app.torii_proxy_pending.lock().is_empty(),
            "{endpoint}: no proxy request is pending"
        );
    }
    // Control: the honest victim through the batch route is queued, and the precheck's
    // writer issues evidence for its signature, so the evidence observation above can see
    // an issued record.
    let (app, key, _, _) = lifecycle_ordinary_fixture(true);
    let victim = lifecycle_ordinary_transaction(
        &app,
        &key,
        vec![Log::new(Level::INFO, "forged witness".to_owned()).into()],
    );
    let response = current_admission_http(
        app.clone(),
        &victim,
        route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(app.queue.active_len(), 1);
    assert!(crate::ed25519_evidence_issued_for_test(&app.state, &victim));
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn current_http_admission_gives_single_and_batch_inputs_the_same_first_refusal() {
    // Review F4/F5 and section D: an earlier refusal keeps its precedence over a bad
    // signature on the single route and in a batch (whose Ed25519 precheck would
    // otherwise refuse the signature first), and a registered multisig authority
    // without its bundle is refused at W2b, not by the direct-signing guard. Each refusal
    // is pinned by its code and its detail.
    async fn refusal(
        app: &SharedAppState,
        transaction: &SignedTransaction,
        endpoint: &str,
    ) -> (StatusCode, Option<String>, String) {
        current_admission_refusal(current_admission_http(app.clone(), transaction, endpoint).await)
            .await
    }
    let (app, key, _, _) = lifecycle_ordinary_fixture(true);
    let builder = || {
        TransactionBuilder::new(
            *app.state.network_id_ref(),
            AccountId::new(key.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "first refusal".to_owned())])
    };
    // A well-formed signature over another payload: the Ed25519 batch refuses it.
    let other_signature = builder()
        .with_instructions([Log::new(Level::INFO, "another payload".to_owned())])
        .sign(key.private_key())
        .signature()
        .clone();
    let mut expired_builder = builder();
    expired_builder.set_creation_time(Duration::from_millis(1));
    expired_builder.set_ttl(Duration::from_secs(1));
    let mut expired = expired_builder.sign(key.private_key());
    expired.set_signature(other_signature);
    // A retired fee metadata key makes the fee intent invalid; signing forms that
    // validate the payload refuse it, so the transaction carries a signature over other
    // bytes, which the Ed25519 batch would refuse.
    let mut legacy_fee = iroha_model_base::metadata::Metadata::default();
    legacy_fee.insert(
        "fee_sponsor".parse().expect("metadata key"),
        Json::new("legacy".to_owned()),
    );
    let invalid_fee = builder()
        .with_metadata(legacy_fee)
        .try_build_with_signature(
            Signature::try_new(key.private_key(), b"other bytes").expect("fixture signature"),
            key.public_key(),
        )
        .expect("the key controls the authority");
    // The expiry detail ends with the admission instant, which differs per request.
    let expired_detail = "failed to accept transaction: Transaction expired at `1001` ms since Unix epoch \
         (current time `";
    let invalid_fee_detail = "failed to accept transaction: invalid fee payment intent: \
         legacy transaction metadata key `fee_sponsor` is not supported";
    for (case, transaction, code, detail, exact) in [
        (
            "expired",
            &expired,
            "transaction_rejected",
            expired_detail,
            false,
        ),
        (
            "invalid fee",
            &invalid_fee,
            iroha_core::tx::SignatureRejectionCode::MalformedSignature.as_str(),
            invalid_fee_detail,
            true,
        ),
    ] {
        for endpoint in [
            route_catalog::pipeline::TRANSACTION.path(),
            route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
        ] {
            let (status, reject_code, message) = refusal(&app, transaction, endpoint).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{case} {endpoint}");
            assert_eq!(reject_code.as_deref(), Some(code), "{case} {endpoint}");
            if exact {
                assert_eq!(message, detail, "{case} {endpoint}");
            } else {
                assert!(message.starts_with(detail), "{case} {endpoint}: {message}");
            }
            assert_eq!(app.queue.active_len(), 0, "{case} {endpoint}");
        }
    }

    let member = checked_torii_test_ed25519_keypair(0xD7, "first refusal multisig member");
    let policy = iroha_data_model::account::MultisigPolicy::new(
        1,
        vec![
            iroha_data_model::account::MultisigMember::new(member.public_key().clone(), 1).unwrap(),
        ],
    )
    .unwrap();
    let multisig = AccountId::new_multisig(policy.clone());
    let app = native_ingress_app_with_world_for_test(World::with(
        [],
        [Account::new(multisig.clone()).build(&multisig)],
        [],
    ));
    let bundled = TransactionBuilder::new(
        *app.state.network_id_ref(),
        multisig,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "direct multisig".to_owned())])
    .sign_multisig_with_policy(&policy, [member.private_key()]);
    let mut fields = norito::json::to_value(&bundled).expect("signed transaction JSON");
    fields
        .as_object_mut()
        .expect("signed transaction object")
        .insert("multisig_signatures".to_owned(), norito::json::Value::Null);
    let unbundled: SignedTransaction =
        norito::json::from_value(fields).expect("a multisig envelope without a bundle decodes");
    for endpoint in [
        route_catalog::pipeline::TRANSACTION.path(),
        route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
    ] {
        assert_eq!(
            refusal(&app, &unbundled, endpoint).await,
            (
                StatusCode::BAD_REQUEST,
                Some(
                    iroha_core::tx::SignatureRejectionCode::MissingSignatures
                        .as_str()
                        .to_owned()
                ),
                "failed to accept transaction: missing multisig signatures for multisig authority"
                    .to_owned(),
            ),
            "{endpoint}"
        );
        assert_eq!(app.queue.active_len(), 0, "{endpoint}");
    }
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn current_http_admission_returns_the_witness_diagnostic_under_one_code() {
    // Review F6 (`specs/account_id_commitment.md` section 4): a witness that breaks its
    // structure (section 5.3, step W3) is refused under one fixed code on every route, and
    // the submitter gets the diagnostic, which tells two malformed witnesses apart.
    let (app, key, _, _) = lifecycle_ordinary_fixture(true);
    let transaction = lifecycle_ordinary_transaction(
        &app,
        &key,
        vec![Log::new(Level::INFO, "malformed witness".to_owned()).into()],
    );
    // The transaction with its witness key replaced by a known algorithm's key of the wrong
    // length: decoding checks no key structure (section 5.2), so it decodes, and step W3
    // refuses it before the binding (W4) and the signature are looked at.
    let malformed = |literal: &str| -> SignedTransaction {
        let content = norito::json::to_string(&transaction).expect("signed transaction JSON");
        let old_key = norito::json::to_string(key.public_key()).expect("witness key JSON");
        assert_eq!(
            content.matches(&old_key).count(),
            1,
            "one witness key literal"
        );
        let new_key = norito::json::to_string(literal).expect("malformed key JSON");
        norito::json::from_str(&content.replace(&old_key, &new_key))
            .expect("decoding reads the key's algorithm and bytes only")
    };
    let mut details = Vec::new();
    for (literal, algorithm) in [("ed0101AA", "ed25519"), ("e70101AA", "secp256k1")] {
        let candidate = malformed(literal);
        assert!(matches!(
            candidate.bound_authority_witness(),
            Err(iroha_data_model::transaction::signed::TransactionSignatureError::MalformedAuthorityWitness(_))
        ));
        let mut route_details = Vec::new();
        for endpoint in [
            route_catalog::pipeline::TRANSACTION.path(),
            route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path(),
            route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
        ] {
            let (status, code, message) = current_admission_refusal(
                current_admission_http(app.clone(), &candidate, endpoint).await,
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{literal} {endpoint}");
            assert_eq!(
                code.as_deref(),
                Some(iroha_core::tx::SignatureRejectionCode::MalformedSignature.as_str()),
                "{literal} {endpoint}"
            );
            assert!(
                message.starts_with(
                    "failed to accept transaction: malformed transaction authority witness: "
                ) && message.contains(algorithm),
                "{literal} {endpoint}: {message}"
            );
            assert_eq!(app.queue.active_len(), 0, "{literal} {endpoint}");
            route_details.push(message);
        }
        route_details.dedup();
        assert_eq!(route_details.len(), 1, "every route returns one diagnostic");
        details.extend(route_details);
    }
    assert_ne!(
        details[0], details[1],
        "the diagnostic tells the witnesses apart"
    );
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn current_http_admission_rejects_actual_multiroute_before_local_custody() {
    let domains = [
        DomainId::try_new("first", "universal").unwrap(),
        DomainId::try_new("second", "secondary").unwrap(),
    ];
    let world = World::with(
        domains
            .iter()
            .cloned()
            .map(|id| Domain::new(id).build(&ALICE_ID)),
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [],
    );
    let app = native_ingress_app_with_world_and_nexus_for_test(
        world,
        multiple_dataspace_nexus_for_test(),
    );
    for domain in &domains {
        bind_domain_name_for_test(&app, &domain.to_string());
    }
    let transaction = TransactionBuilder::new(
        *app.state.network_id_ref(),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(domains.into_iter().map(|domain| {
        iroha_data_model::isi::SetKeyValue::domain(
            domain,
            "current_admission".parse().unwrap(),
            iroha_primitives::json::Json::new(true),
        )
    }))
    .sign(ALICE_KEYPAIR.private_key());
    let plan = app
        .queue
        .route_payload_plan_with_state(transaction.payload(), &app.state)
        .unwrap();
    assert!(
        !matches!(plan, RoutingPlan::Single(_)),
        "exercise actual two-dataspace routing"
    );
    let before = lifecycle_pending_wire(&app);
    for endpoint in [
        route_catalog::pipeline::TRANSACTION.path(),
        route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path(),
        route_catalog::pipeline::TRANSACTIONS_BATCH.path(),
    ] {
        assert_unsupported_current_admission(
            current_admission_http(app.clone(), &transaction, endpoint).await,
        )
        .await;
        assert_eq!(app.queue.active_len(), 0);
        assert_eq!(lifecycle_pending_wire(&app), before);
    }
}

/// Decode the error envelope of `response`, whatever format was negotiated.
#[cfg(feature = "connect")]
async fn anonymous_ballot_error_envelope(response: Response) -> iroha_torii_shared::ErrorEnvelope {
    let is_json = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    if is_json {
        norito::json::from_slice(&bytes).unwrap()
    } else {
        norito::decode_from_bytes(&bytes).unwrap()
    }
}

#[cfg(feature = "connect")]
#[tokio::test]
async fn the_account_authenticated_entrypoint_route_never_carries_an_anonymous_ballot() {
    use iroha_version::codec::EncodeVersioned as _;
    use tower::ServiceExt as _;
    let (app, _, _, _) = lifecycle_ordinary_fixture(true);
    let entry = crate::anonymous_ballot_test_support::entrypoint(*app.state.network_id_ref());
    let endpoint = route_catalog::pipeline::TRANSACTION_ENTRYPOINT.path();
    let router = axum::Router::new()
        .route(
            endpoint,
            axum::routing::post(super::handler_post_transaction_entrypoint),
        )
        .with_state(app.clone());
    for (mime, body) in [
        (crate::utils::NORITO_MIME_TYPE, entry.encode_versioned()),
        (
            "application/json",
            format!(
                "{{\"version\":1,\"content\":{}}}",
                norito::json::to_json(&entry).unwrap()
            )
            .into_bytes(),
        ),
    ] {
        let response = router
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(endpoint)
                    .header(axum::http::header::CONTENT_TYPE, mime)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        // The ballot has a route of its own: no token or transaction permit is spent on it.
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(
            response
                .headers()
                .get("x-iroha-transactions-accepted")
                .is_none()
        );
        let envelope = anonymous_ballot_error_envelope(response).await;
        assert_eq!(envelope.code, "anonymous_ballot_route_required");
        assert!(envelope.message.contains("/v1/gov/anonymous-ballots"));
        assert_eq!(app.queue.active_len(), 0);
        assert!(lifecycle_pending_wire(&app).is_empty());
    }
}

#[cfg(all(feature = "connect", feature = "app_api"))]
#[tokio::test]
async fn the_anonymous_ballot_route_decides_a_body_without_any_caller_credential() {
    use tower::ServiceExt as _;
    let (app, _, _, _) = lifecycle_ordinary_fixture(true);
    let submit = route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT;
    let router = axum::Router::new()
        .route(
            submit.path(),
            axum::routing::post(super::handler_gov_anonymous_ballot_submit),
        )
        .with_state(app.clone());
    let TransactionEntrypoint::AnonymousBallot(envelope) =
        crate::anonymous_ballot_test_support::entrypoint(*app.state.network_id_ref())
    else {
        unreachable!("a ballot entrypoint")
    };
    let post = |mime: Option<&'static str>, body: Vec<u8>| {
        let mut request = axum::http::Request::builder()
            .method("POST")
            .uri(submit.path());
        if let Some(mime) = mime {
            request = request.header(axum::http::header::CONTENT_TYPE, mime);
        }
        router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
    };
    let norito = Some(crate::utils::NORITO_MIME_TYPE);

    // This root's selection installs no anonymous family: the queue's ballot partition gives
    // the well-formed envelope no route. Only the stable code leaves the node.
    let response = post(norito, envelope.as_bytes().to_vec()).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response.headers()[axum::http::header::CACHE_CONTROL],
        "no-store"
    );
    let refusal = anonymous_ballot_error_envelope(response).await;
    assert_eq!(refusal.code, "anonymous_ballot_not_admitted");
    assert_eq!(refusal.message, "the anonymous ballot was not admitted");

    // A body that is not one canonical envelope frame, another media type, and a body
    // above the route's own limit.
    let response = post(norito, vec![0x5a; 512]).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        anonymous_ballot_error_envelope(response).await.code,
        "anonymous_ballot_malformed"
    );
    for mime in [None, Some("application/json")] {
        let response = post(mime, envelope.as_bytes().to_vec()).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(
            anonymous_ballot_error_envelope(response).await.code,
            "anonymous_ballot_unsupported_media_type"
        );
    }
    let response = post(norito, vec![0; app.anonymous_ballot_max_body_bytes + 1])
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        anonymous_ballot_error_envelope(response).await.code,
        "anonymous_ballot_oversize"
    );

    // Nothing became resident, no ordinary transaction permit was taken, and every ballot
    // permit came back.
    assert_eq!(app.queue.active_len(), 0);
    assert!(lifecycle_pending_wire(&app).is_empty());
    let defaults = iroha_config::parameters::actual::AnonymousBallotIngress::default();
    assert_eq!(
        app.anonymous_ballot_ingress_inflight.available_permits(),
        defaults.max_concurrent_compute_jobs.get()
    );
    assert_eq!(
        app.anonymous_ballot_max_body_bytes,
        defaults.max_body_bytes.get()
    );
    assert_eq!(
        app.transaction_ingress_compute_inflight.available_permits(),
        iroha_config::parameters::actual::TransactionIngress::default()
            .max_concurrent_compute_jobs
            .get()
    );
}

/// Anybody may open a submission, and the route has few permits: an upload that never ends must
/// not hold one of them.
#[cfg(all(feature = "connect", feature = "app_api"))]
#[tokio::test]
async fn stalled_ballot_uploads_hold_no_ballot_permit() {
    use futures::StreamExt as _;
    use tower::ServiceExt as _;
    let (app, _, _, _) = lifecycle_ordinary_fixture(true);
    let submit = route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT;
    let router = axum::Router::new()
        .route(
            submit.path(),
            axum::routing::post(super::handler_gov_anonymous_ballot_submit),
        )
        .with_state(app.clone());
    let post = |body: Body| {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(submit.path())
            .header(
                axum::http::header::CONTENT_TYPE,
                crate::utils::NORITO_MIME_TYPE,
            );
        router.clone().oneshot(request.body(body).unwrap())
    };
    let permits = app.anonymous_ballot_ingress_inflight.available_permits();
    let mut stalled = Vec::new();
    for _ in 0..=permits {
        let start = futures::stream::iter([Ok::<_, std::io::Error>(
            axum::body::Bytes::from_static(b"ballot"),
        )]);
        let mut upload = Box::pin(post(Body::from_stream(
            start.chain(futures::stream::pending()),
        )));
        assert!(futures::poll!(upload.as_mut()).is_pending());
        stalled.push(upload);
    }
    assert_eq!(
        app.anonymous_ballot_ingress_inflight.available_permits(),
        permits
    );
    let response = post(Body::from(vec![0x5a; 512])).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a complete body is decided while others stall"
    );
    drop(stalled);
}

/// Both ballot bounds are global: they hold before any body byte is read, whatever the caller
/// says about itself, and a throttled submission spends no ordinary transaction permit.
#[cfg(all(feature = "connect", feature = "app_api"))]
#[tokio::test]
async fn the_anonymous_ballot_route_throttles_before_it_reads_a_body_or_a_caller() {
    use tower::ServiceExt as _;
    let (mut app, _, _, _) = lifecycle_ordinary_fixture(true);
    let burst = std::num::NonZeroU32::new(3).unwrap();
    Arc::get_mut(&mut app)
        .expect("unique app state")
        .anonymous_ballot_rate_limiter =
        super::limits::RateLimiter::new_without_refill_for_tests(burst);
    let submit = route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT;
    let router = axum::Router::new()
        .route(
            submit.path(),
            axum::routing::post(super::handler_gov_anonymous_ballot_submit),
        )
        .with_state(app.clone());
    let post = |caller: u8, body: Body| {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(submit.path())
            .header(
                axum::http::header::CONTENT_TYPE,
                crate::utils::NORITO_MIME_TYPE,
            )
            .header("x-forwarded-for", format!("192.0.2.{caller}"))
            .header("x-api-token", format!("caller-{caller}"));
        router.clone().oneshot(request.body(body).unwrap())
    };
    let unread = || {
        Body::from_stream(futures::stream::poll_fn(
            |_| -> std::task::Poll<Option<Result<axum::body::Bytes, std::io::Error>>> {
                panic!("a throttled ballot body was read")
            },
        ))
    };
    let assert_throttled = |response: &Response| {
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
    };

    // Every compute permit is taken: the first token is spent, the body is not read.
    let permits = app
        .anonymous_ballot_ingress_inflight
        .clone()
        .try_acquire_many_owned(
            u32::try_from(app.anonymous_ballot_ingress_inflight.available_permits()).unwrap(),
        )
        .expect("every ballot permit");
    assert_throttled(&post(1, unread()).await.unwrap());
    drop(permits);

    // Two more tokens decide two bodies. The next caller has a different address and token
    // and is still throttled, because no caller attribute keys the rate.
    for caller in [2, 3] {
        let response = post(caller, Body::from(vec![0x5a; 512])).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert_throttled(&post(4, unread()).await.unwrap());

    assert_eq!(app.queue.active_len(), 0);
    assert_eq!(
        app.anonymous_ballot_ingress_inflight.available_permits(),
        iroha_config::parameters::actual::AnonymousBallotIngress::default()
            .max_concurrent_compute_jobs
            .get()
    );
    assert_eq!(
        app.transaction_ingress_compute_inflight.available_permits(),
        iroha_config::parameters::actual::TransactionIngress::default()
            .max_concurrent_compute_jobs
            .get()
    );
}

#[cfg(all(feature = "connect", feature = "app_api"))]
#[tokio::test]
async fn anonymous_family_reads_take_one_canonical_key_and_report_absent_records() {
    let (app, _, _, _) = lifecycle_ordinary_fixture(true);
    // A scope is exactly 128 lowercase hexadecimal characters; an attempt id exactly 64.
    for scope in [
        String::new(),
        "zz".repeat(64),
        "AB".repeat(64),
        "0".repeat(127),
        "0".repeat(129),
    ] {
        let error = crate::gov::handle_gov_anonymous_ballot_board_read(&app.state, &scope)
            .expect_err("a noncanonical scope");
        assert_eq!(
            error.into_response().status(),
            StatusCode::BAD_REQUEST,
            "{scope}"
        );
    }
    for id in [String::new(), "zz".repeat(32), "0".repeat(63)] {
        let error = crate::gov::handle_gov_anonymous_parliament_attempt_read(&app.state, &id)
            .expect_err("a noncanonical attempt identifier");
        assert_eq!(
            error.into_response().status(),
            StatusCode::BAD_REQUEST,
            "{id}"
        );
    }
    // This chain keeps no anonymous-family record: both reads are absent, never empty bytes.
    assert!(matches!(
        crate::gov::handle_gov_anonymous_ballot_board_read(&app.state, &"5a".repeat(64)),
        Err(super::Error::AppNotFound {
            code: "anonymous_ballot_board_not_found",
            ..
        })
    ));
    assert!(matches!(
        crate::gov::handle_gov_anonymous_parliament_attempt_read(&app.state, &"5a".repeat(32)),
        Err(super::Error::AppNotFound {
            code: "anonymous_parliament_attempt_not_found",
            ..
        })
    ));
    // A projection is canonical Norito bytes that no cache keeps.
    let response = super::anonymous_family_projection_response(vec![1, 2, 3]);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[axum::http::header::CONTENT_TYPE],
        crate::utils::NORITO_MIME_TYPE
    );
    assert_eq!(
        response.headers()[axum::http::header::CACHE_CONTROL],
        "no-store"
    );
}

#[cfg(feature = "app_api")]
#[test]
fn anonymous_ballot_refusals_expose_only_allowlisted_stable_codes() {
    for (reason, code) in [
        (
            "anonymous_ballot_insufficient_stamp: the admission stamp does not reach 28 bits",
            "anonymous_ballot_insufficient_stamp",
        ),
        (
            "anonymous_ballot_proof_rejected: detail of the verifier",
            "anonymous_ballot_proof_rejected",
        ),
        (
            "anonymous_ballot_casting_closed",
            "anonymous_ballot_casting_closed",
        ),
        // Anything else, including a size refusal of the generic queue and a code that is a
        // nullifier status, is the one generic refusal: its text never leaves the node.
        (
            "transaction of 300000 bytes exceeds the global route",
            "anonymous_ballot_not_admitted",
        ),
        (
            "anonymous_ballot_nullifier_pending: held",
            "anonymous_ballot_not_admitted",
        ),
        ("", "anonymous_ballot_not_admitted"),
    ] {
        assert_eq!(
            super::anonymous_ballot_rejection_code(reason),
            code,
            "{reason}"
        );
    }
}

/// These controls deliberately use pristine State instead of the ready app policy fixture.
mod committed_crypto_policy_admission {
    use super::*;
    use crate::routing::MaybeTelemetry;
    use iroha_core::tx::{
        DecodedVersionedSignedTransaction, Ed25519BatchVerdict, SignatureRejectionCode,
    };
    use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
    use iroha_version::codec::EncodeVersioned as _;

    fn fixture(policy: Option<CryptoAdmissionPolicyV1>) -> (Arc<IrohaState>, SignedTransaction) {
        let key = checked_torii_test_ed25519_keypair(0xD3, "committed policy admission signer");
        let authority = AccountId::new(key.public_key().clone());
        let world = World::with([], [Account::new(authority.clone()).build(&authority)], []);
        if let Some(policy) = policy {
            let mut block = world.block();
            block
                .set_parameter_for_testing(policy.into_parameter().unwrap())
                .unwrap();
            block.commit();
        }
        let state = Arc::new(IrohaState::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        let transaction = TransactionBuilder::new(
            *state.network_id_ref(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "original committed policy".to_owned(),
        )])
        .sign(key.private_key());
        (state, transaction)
    }

    fn decode(candidate: &SignedTransaction) -> DecodedVersionedSignedTransaction {
        DecodedVersionedSignedTransaction::decode_versioned(&candidate.encode_versioned()).unwrap()
    }

    /// The committed admission context of `state` now; the fixture commits a crypto policy.
    fn committed_admission(state: &IrohaState) -> crate::TransactionAdmissionContext {
        crate::TransactionAdmissionContext::committed(
            state,
            iroha_core::tx::AdmissionTime::capture(),
        )
        .expect("the fixture commits a crypto policy")
    }

    /// One Ed25519 batch over `candidates` under `admission`: each input's decoded form with
    /// the verdict Core's batch reached for it.
    fn batch(
        state: &Arc<IrohaState>,
        candidates: &[&SignedTransaction],
        admission: &crate::TransactionAdmissionContext,
    ) -> Vec<(DecodedVersionedSignedTransaction, Ed25519BatchVerdict)> {
        let decoded: Vec<_> = candidates
            .iter()
            .map(|candidate| decode(candidate))
            .collect();
        let verdicts =
            precheck_transaction_batch_ed25519(&decoded, 8, Some(admission), Some(state), false);
        decoded.into_iter().zip(verdicts).collect()
    }

    /// Admit one input of a batch formed under `admission` with `verdict`.
    fn admit(
        state: &Arc<IrohaState>,
        decoded: DecodedVersionedSignedTransaction,
        admission: &crate::TransactionAdmissionContext,
        verdict: Ed25519BatchVerdict,
    ) -> Result<AcceptedTransaction<'static>, Error> {
        routing::accept_decoded_signed_transaction_for_ingress_at(
            state,
            decoded,
            &MaybeTelemetry::disabled(),
            Some(admission),
            verdict,
        )
    }

    fn signature_code(
        outcome: Result<AcceptedTransaction<'static>, Error>,
    ) -> SignatureRejectionCode {
        match outcome.expect_err("the input is refused") {
            Error::AcceptTransaction(AcceptTransactionFail::SignatureVerification(failure)) => {
                failure.code()
            }
            other => panic!("expected a signature verdict, got {other:?}"),
        }
    }

    fn ingress(
        state: &Arc<IrohaState>,
        transaction: &SignedTransaction,
        mode: usize,
    ) -> Result<AcceptedTransaction<'static>, Error> {
        let telemetry = MaybeTelemetry::disabled();
        if mode == 0 {
            return routing::accept_transaction_for_ingress(state, transaction.clone(), &telemetry);
        }
        if mode == 1 {
            return routing::accept_decoded_signed_transaction_for_ingress(
                state,
                decode(transaction),
                &telemetry,
            );
        }
        let admission = crate::TransactionAdmissionContext::committed(
            state,
            iroha_core::tx::AdmissionTime::capture(),
        );
        let mut decoded = vec![decode(transaction)];
        let verdict =
            precheck_transaction_batch_ed25519(&decoded, 8, admission.as_ref(), Some(state), false)
                .remove(0);
        // Without a committed policy no batch forms, and under one that denies Ed25519 the
        // checks refuse the input before it joins a batch: its admission refuses it itself.
        assert_eq!(
            verdict.is_verified(),
            admission
                .as_ref()
                .is_some_and(|admission| admission.policy.allows(iroha_crypto::Algorithm::Ed25519))
        );
        routing::accept_decoded_signed_transaction_for_ingress_at(
            state,
            decoded.remove(0),
            &telemetry,
            admission.as_ref(),
            verdict,
        )
    }

    #[tokio::test]
    async fn pristine_state_crypto_policy_defers_all_ingress_variants_without_rejection() {
        let (state, transaction) = fixture(None);
        let original = transaction.encode_versioned();
        assert!(
            state
                .transaction_admission_parameters()
                .require_crypto_policy()
                .is_err()
        );
        for mode in 0..3 {
            let error = ingress(&state, &transaction, mode).expect_err("no genesis policy owner");
            assert!(
                matches!(&error, Error::TransactionAdmissionDeferred(original)
                if original.reason() == ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable)
            );
            let response = error.into_response();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
            assert!(response.headers().get("x-iroha-reject-code").is_none());
            assert!(
                response
                    .headers()
                    .get("x-iroha-transactions-accepted")
                    .is_none()
            );
            assert_eq!(transaction.encode_versioned(), original);
            assert!(!state.has_committed_entrypoint(transaction.hash_as_entrypoint()));
        }
    }

    #[tokio::test]
    async fn pre_signature_checks_defer_the_pin_multisig_and_recovery_routes() {
        // Review round 3B, F3: these handlers start with `submission_pre_signature_checks`
        // and pass its error out with `?`; OpenAPI documents the resulting 503.
        let (state, transaction) = fixture(None);
        let error = routing::submission_pre_signature_checks(&state, &transaction)
            .expect_err("no committed crypto policy");
        assert!(
            matches!(&error, Error::TransactionAdmissionDeferred(original)
            if original.reason() == ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable)
        );
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
        assert!(response.headers().get("x-iroha-reject-code").is_none());
        let is_json = response
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("application/json"));
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("deferral body");
        let envelope: iroha_torii_shared::ErrorEnvelope = if is_json {
            norito::json::from_slice(&bytes).expect("JSON error envelope")
        } else {
            norito::decode_from_bytes(&bytes).expect("Norito error envelope")
        };
        assert_eq!(envelope.code, "transaction_admission_deferred");
    }

    #[test]
    fn explicit_committed_policy_controls_every_ingress_signature_path() {
        let (allowed, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
        ));
        let original = transaction.encode_versioned();
        for mode in 0..3 {
            let accepted = ingress(&allowed, &transaction, mode).expect("explicit member admitted");
            assert_eq!(accepted.external(), Some(&transaction));
            assert_eq!(transaction.encode_versioned(), original);
        }
        let (denied, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Secp256k1]).unwrap(),
        ));
        for mode in 0..3 {
            match ingress(&denied, &transaction, mode).expect_err("no implicit Ed25519 membership")
            {
                Error::AcceptTransaction(AcceptTransactionFail::SignatureVerification(failure)) => {
                    assert_eq!(
                        failure.code(),
                        SignatureRejectionCode::AlgorithmNotPermitted
                    )
                }
                other => panic!("expected explicit policy denial, got {other:?}"),
            }
        }
    }

    #[test]
    fn every_ingress_path_refuses_a_witness_that_does_not_bind_before_any_signature() {
        // The forgery input of `specs/account_id_commitment.md` section 4: the registered
        // account's payload with another key's witness and that key's signature over the
        // final payload, which verifies under the witness key. The checks before step S run
        // before batching (section 5.3, "Batch prechecks"), so it joins no batch. The last
        // path presents the strongest positive verdict a faulty caller could: the honest
        // input's own `Verified` receipt. Admission must still refuse at the binding (W4)
        // before any verdict or signature is looked at.
        let (state, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
        ));
        let signer = checked_torii_test_ed25519_keypair(0xD4, "unbound witness signer");
        let foreign = crate::forged_witness_transaction_for_test(&transaction, &signer);
        let admission = committed_admission(&state);
        assert!(
            decode(&foreign)
                .single_ed25519_batch_parts(
                    &admission.network_id,
                    admission.max_clock_drift,
                    admission.limits,
                    &admission.policy,
                    &admission.at,
                )
                .is_none()
        );
        let mut inputs = batch(&state, &[&transaction, &foreign], &admission);
        let (foreign_decoded, foreign_verdict) = inputs.remove(1);
        let (_, honest_verdict) = inputs.remove(0);
        assert!(matches!(foreign_verdict, Ed25519BatchVerdict::NotInBatch));
        assert!(honest_verdict.is_verified());
        let telemetry = MaybeTelemetry::disabled();
        let outcomes = [
            routing::accept_transaction_for_ingress(&state, foreign.clone(), &telemetry),
            routing::accept_decoded_signed_transaction_for_ingress(
                &state,
                decode(&foreign),
                &telemetry,
            ),
            admit(&state, foreign_decoded, &admission, foreign_verdict),
            admit(&state, decode(&foreign), &admission, honest_verdict),
        ];
        for outcome in outcomes {
            assert_eq!(
                signature_code(outcome),
                SignatureRejectionCode::AuthorityWitnessMismatch
            );
        }
    }

    #[test]
    fn a_negative_batch_verdict_keeps_the_envelope_refusal_first() {
        // Review F4. Batch selection runs the same checks before step S as admission, so
        // an input with an envelope refusal (here its network) and a bad signature joins
        // no batch, and its admission at the batch instant gives the envelope refusal. A
        // negative verdict is consumed at step S only: even with one (here a copy's failed
        // ticket), the envelope refusal comes first, as for an individual submission. With a
        // valid envelope the batch verdict stands.
        let (state, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
        ));
        let key = checked_torii_test_ed25519_keypair(0xD3, "committed policy admission signer");
        // A well-formed signature over another payload.
        let wrong_signature = |mut candidate: SignedTransaction| {
            candidate.set_signature(
                TransactionBuilder::new(
                    *state.network_id_ref(),
                    transaction.authority().clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([Log::new(Level::INFO, "another payload".to_owned())])
                .sign(key.private_key())
                .signature()
                .clone(),
            );
            candidate
        };
        let foreign = wrong_signature(
            TransactionBuilder::new(
                NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
                    Hash::new(b"foreign batch verdict genesis"),
                )),
                transaction.authority().clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "foreign network".to_owned())])
            .sign(key.private_key()),
        );
        let local = wrong_signature(transaction.clone());
        let admission = committed_admission(&state);
        // The local input appears twice: both copies share its failed equation, and each
        // carries its own ticket.
        let mut inputs = batch(&state, &[&foreign, &local, &local], &admission);
        let (local_decoded, local_verdict) = inputs.remove(2);
        let (_, copy_verdict) = inputs.remove(1);
        let (foreign_decoded, foreign_verdict) = inputs.remove(0);
        assert!(matches!(foreign_verdict, Ed25519BatchVerdict::NotInBatch));
        for verdict in [&local_verdict, &copy_verdict] {
            assert!(
                verdict.failure_detail().is_some(),
                "the batch refuses the local signature"
            );
        }
        // The foreign input's own verdict (none) and a negative verdict for another input:
        // admission at the batch instant refuses its network either way.
        for (decoded, verdict) in [
            (foreign_decoded, foreign_verdict),
            (decode(&foreign), copy_verdict),
        ] {
            assert!(matches!(
                admit(&state, decoded, &admission, verdict).expect_err("the input is refused"),
                Error::AcceptTransaction(AcceptTransactionFail::TransactionDomainMismatch(_))
            ));
        }
        assert_eq!(
            signature_code(admit(&state, local_decoded, &admission, local_verdict)),
            SignatureRejectionCode::InvalidSignature
        );
    }

    #[test]
    fn an_input_in_a_failed_chunk_is_verified_on_its_own_signature() {
        // A failed chunk names only its first bad equation, so the other inputs' equations
        // are unknown. They get no verdict and their admission verifies them itself at the
        // batch instant: a valid input is admitted, not dropped or refused with its chunk.
        let (state, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
        ));
        let key = checked_torii_test_ed25519_keypair(0xD3, "committed policy admission signer");
        let mut invalid = TransactionBuilder::new(
            *state.network_id_ref(),
            transaction.authority().clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "invalid in its chunk".to_owned())])
        .sign(key.private_key());
        invalid.set_signature(transaction.signature().clone());
        let admission = committed_admission(&state);
        let mut inputs = batch(&state, &[&transaction, &invalid], &admission);
        let (invalid_decoded, invalid_verdict) = inputs.remove(1);
        let (valid_decoded, valid_verdict) = inputs.remove(0);
        assert!(matches!(valid_verdict, Ed25519BatchVerdict::NotInBatch));
        assert!(invalid_verdict.failure_detail().is_some());
        let accepted = admit(&state, valid_decoded, &admission, valid_verdict)
            .expect("the valid input is admitted on its own signature");
        assert_eq!(accepted.external(), Some(&transaction));
        assert_eq!(
            signature_code(admit(&state, invalid_decoded, &admission, invalid_verdict)),
            SignatureRejectionCode::InvalidSignature
        );
    }

    #[test]
    fn a_batch_input_is_judged_at_the_batch_instant_whatever_its_neighbour() {
        // Review F2. Every input of a batch is admitted at the instant its batch was formed,
        // whether the batch verified it or its chunk failed at a neighbour's equation. Two
        // inputs cross a time boundary between the batch instant and their admission: one
        // valid then and expired after, one beyond the clock-drift bound then and within it
        // after. Each gets its verdict at the batch instant, the same beside a valid and an
        // invalid neighbour.
        let (state, transaction) = fixture(Some(
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519]).unwrap(),
        ));
        let key = checked_torii_test_ed25519_keypair(0xD3, "committed policy admission signer");
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch");
        let admission = committed_admission(&state);
        let window = Duration::from_millis(1_500);
        let build = |label: &str, creation_time: Duration, ttl: Duration| {
            let mut builder = TransactionBuilder::new(
                *state.network_id_ref(),
                transaction.authority().clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, label.to_owned())]);
            builder.set_creation_time(creation_time);
            builder.set_ttl(ttl);
            builder.sign(key.private_key())
        };
        let expiring = build("expiring input", before, window);
        let early_offset = window
            .checked_sub(Duration::from_millis(500))
            .expect("the batch window exceeds the half-second margin");
        let early = build(
            "early input",
            before + admission.max_clock_drift + early_offset,
            Duration::from_secs(60),
        );
        let neighbour = build("valid neighbour", before, Duration::from_secs(60));
        let mut bad_neighbour = neighbour.clone();
        bad_neighbour.set_signature(transaction.signature().clone());
        let valid_batch = batch(&state, &[&expiring, &early, &neighbour], &admission);
        let failed_batch = batch(&state, &[&expiring, &early, &bad_neighbour], &admission);
        assert!(valid_batch[0].1.is_verified());
        assert!(matches!(failed_batch[0].1, Ed25519BatchVerdict::NotInBatch));
        assert!(failed_batch[2].1.failure_detail().is_some());

        // Cross both boundaries, and check that an admission captured now sees them crossed.
        let crossed = before + window + Duration::from_millis(200);
        while std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is past the epoch")
            < crossed
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let telemetry = MaybeTelemetry::disabled();
        assert!(matches!(
            routing::accept_decoded_signed_transaction_for_ingress(
                &state,
                decode(&expiring),
                &telemetry
            ),
            Err(Error::AcceptTransaction(
                AcceptTransactionFail::TransactionExpired { .. }
            ))
        ));
        routing::accept_decoded_signed_transaction_for_ingress(&state, decode(&early), &telemetry)
            .expect("within the drift bound now");

        for (neighbour_valid, inputs) in [(true, valid_batch), (false, failed_batch)] {
            let mut inputs = inputs.into_iter();
            let (decoded, verdict) = inputs.next().expect("the expiring input");
            let accepted = admit(&state, decoded, &admission, verdict).unwrap_or_else(|error| {
                panic!("valid at the batch instant (neighbour valid: {neighbour_valid}): {error:?}")
            });
            assert_eq!(accepted.external(), Some(&expiring));
            let (decoded, verdict) = inputs.next().expect("the early input");
            match admit(&state, decoded, &admission, verdict) {
                Err(Error::AcceptTransaction(AcceptTransactionFail::TransactionInTheFuture {
                    now_ms,
                    ..
                })) => assert!(
                    now_ms < crossed.as_millis(),
                    "judged at the batch instant (neighbour valid: {neighbour_valid})"
                ),
                other => panic!(
                    "beyond the drift bound at the batch instant (neighbour valid: \
                     {neighbour_valid}): {other:?}"
                ),
            }
            let (decoded, verdict) = inputs.next().expect("the neighbour");
            let outcome = admit(&state, decoded, &admission, verdict);
            if neighbour_valid {
                outcome.expect("the valid neighbour is admitted");
            } else {
                assert_eq!(
                    signature_code(outcome),
                    SignatureRejectionCode::InvalidSignature
                );
            }
        }
    }

    #[test]
    fn direct_multisig_refusal_follows_the_core_admission_checks() {
        // A registered multisig authority signing directly is refused (multisig
        // propose/approve is the route), but only after Core admits the transaction:
        // without its bundle it is refused at W2b (`specs/account_id_commitment.md`
        // section 5.3), registered or not.
        let member = checked_torii_test_ed25519_keypair(0xD5, "direct multisig member");
        let policy = iroha_data_model::account::MultisigPolicy::new(
            1,
            vec![
                iroha_data_model::account::MultisigMember::new(member.public_key().clone(), 1)
                    .unwrap(),
            ],
        )
        .unwrap();
        let authority = AccountId::new_multisig(policy.clone());
        for registered in [true, false] {
            let accounts = if registered {
                vec![Account::new(authority.clone()).build(&authority)]
            } else {
                Vec::new()
            };
            let world = World::with([], accounts, []);
            let mut block = world.block();
            block
                .set_parameter_for_testing(
                    CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Ed25519])
                        .unwrap()
                        .into_parameter()
                        .unwrap(),
                )
                .unwrap();
            block.commit();
            let state = Arc::new(IrohaState::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            ));
            let bundled = TransactionBuilder::new(
                *state.network_id_ref(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "direct multisig".to_owned())])
            .sign_multisig_with_policy(&policy, [member.private_key()]);
            let mut fields = norito::json::to_value(&bundled).expect("signed transaction JSON");
            fields
                .as_object_mut()
                .expect("signed transaction object")
                .insert("multisig_signatures".to_owned(), norito::json::Value::Null);
            let unbundled: SignedTransaction = norito::json::from_value(fields)
                .expect("a multisig envelope without a bundle decodes");
            for mode in 0..2 {
                let code =
                    |transaction: &SignedTransaction| match ingress(&state, transaction, mode) {
                        Err(Error::AcceptTransaction(
                            AcceptTransactionFail::SignatureVerification(failure),
                        )) => Some(failure.code()),
                        Ok(_) => None,
                        Err(other) => panic!("unexpected refusal: {other:?}"),
                    };
                assert_eq!(
                    code(&unbundled),
                    Some(SignatureRejectionCode::MissingSignatures),
                    "registered={registered} mode={mode}"
                );
                assert_eq!(
                    code(&bundled),
                    registered.then_some(SignatureRejectionCode::UnsupportedAuthority),
                    "registered={registered} mode={mode}"
                );
            }
        }
    }

    #[test]
    fn ready_fixture_preserves_an_explicit_restrictive_policy() {
        let mut world = World::default();
        let policy =
            CryptoAdmissionPolicyV1::new(vec![iroha_crypto::Algorithm::Secp256k1]).unwrap();
        let mut block = world.block();
        block
            .set_parameter_for_testing(policy.clone().into_parameter().unwrap())
            .unwrap();
        block.commit();
        crate::test_utils::author_ready_fixture_crypto_policy(&mut world);
        let state = IrohaState::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        assert_eq!(
            state
                .transaction_admission_parameters()
                .require_crypto_policy()
                .unwrap(),
            &policy
        );
    }

    #[test]
    fn unavailable_crypto_implementation_remains_typed_through_public_error_adapters() {
        // This is an adapter control. Actual backend-absence verification requires
        // the Crypto/model minimal-feature controls; this fixed cause is not a signature verdict.
        let expected = iroha_crypto::UnsupportedImplementation {
            algorithm: iroha_crypto::Algorithm::MlDsa,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        };
        for direct in [false, true] {
            let failure = AcceptTransactionFail::CryptoImplementationUnavailable(expected);
            let error = if direct {
                Error::AcceptTransaction(failure)
            } else {
                Error::from(failure)
            };
            assert_eq!(error.status_code(), StatusCode::SERVICE_UNAVAILABLE);
            let error = error.classify_transaction_admission();
            let Error::TransactionAdmissionDeferred(original) = error else {
                panic!("unavailable implementation is unfinished local admission");
            };
            assert_eq!(
                original.reason(),
                ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(expected)
            );
            assert!(original.decode_refusal().is_none());
            assert!(original.allocation_refusal().is_none());
            let response = Error::TransactionAdmissionDeferred(original).into_response();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
            assert!(response.headers().get("x-iroha-reject-code").is_none());
            assert!(
                response
                    .headers()
                    .get("x-iroha-transactions-accepted")
                    .is_none()
            );
        }
    }

    #[test]
    fn an_unmeasured_length_is_a_retryable_local_refusal() {
        // Core refuses step L as `LengthUnmeasured` when an enclosing encode-work budget stops
        // the canonical length count: a local resource refusal, never a verdict on the
        // transaction, so Torii defers it (503, retryable) and sends no reject code.
        let expected = ivm::error::ExecutionDeferral::ActiveMemoryCapacity;
        for direct in [false, true] {
            let failure = AcceptTransactionFail::LengthUnmeasured(expected);
            let error = if direct {
                Error::AcceptTransaction(failure)
            } else {
                Error::from(failure)
            };
            assert_eq!(error.status_code(), StatusCode::SERVICE_UNAVAILABLE);
            let Error::TransactionAdmissionDeferred(original) =
                error.classify_transaction_admission()
            else {
                panic!("an unmeasured length is unfinished local admission");
            };
            assert_eq!(original.reason(), expected);
            let response = Error::TransactionAdmissionDeferred(original).into_response();
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
            assert!(response.headers().get("x-iroha-reject-code").is_none());
        }
    }

    #[test]
    fn an_unencoded_signed_message_is_a_retryable_local_refusal() {
        // Core refuses step S as `MessageUnencoded` when this node could not encode the signed
        // message (an allocation or encode-work refusal, B5): a local resource refusal, never a
        // verdict on the transaction. Built directly or converted, Torii defers it (503,
        // retryable) and sends no reject code.
        for expected in [
            ivm::error::ExecutionDeferral::AllocationUnavailable,
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity,
        ] {
            for direct in [false, true] {
                let failure = AcceptTransactionFail::MessageUnencoded(expected);
                let error = if direct {
                    Error::AcceptTransaction(failure)
                } else {
                    Error::from(failure)
                };
                assert_eq!(error.status_code(), StatusCode::SERVICE_UNAVAILABLE);
                let Error::TransactionAdmissionDeferred(original) =
                    error.classify_transaction_admission()
                else {
                    panic!("an unencoded signed message is unfinished local admission");
                };
                assert_eq!(original.reason(), expected);
                let response = Error::TransactionAdmissionDeferred(original).into_response();
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
                assert!(response.headers().get("x-iroha-reject-code").is_none());
            }
        }
    }
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn application_ballots_cannot_spend_parliament_body_slots_or_burst() {
    let config = iroha_config::parameters::actual::AnonymousBallotIngress {
        max_concurrent_compute_jobs: 2.try_into().unwrap(),
        submissions_per_sec: 16.try_into().unwrap(),
        submission_burst: 4.try_into().unwrap(),
        ..Default::default()
    };
    let mut shares = super::BallotIngressShares::new(config);
    shares.applications.rate =
        super::limits::RateLimiter::new_without_refill_for_tests(std::num::NonZeroU32::MIN);
    let poll = shares.acquire(true).await.unwrap();
    assert!(shares.acquire(true).await.is_none());
    let parliament = shares.acquire(false).await.unwrap();
    drop(poll);
    assert!(shares.acquire(true).await.is_none());
    drop(parliament);
    assert!(shares.acquire(false).await.is_some());
    let one =
        super::BallotIngressShares::new(iroha_config::parameters::actual::AnonymousBallotIngress {
            max_concurrent_compute_jobs: std::num::NonZeroUsize::MIN,
            ..config
        });
    assert!(one.acquire(true).await.is_none());
    assert!(one.acquire(false).await.is_some());
}

#[cfg(all(feature = "connect", feature = "app_api"))]
#[tokio::test]
async fn disabled_poll_endpoint_never_reads_a_body_or_spends_parliament_capacity() {
    use tower::ServiceExt as _;
    let (mut app, _, _, _) = lifecycle_ordinary_fixture(true);
    Arc::get_mut(&mut app)
        .unwrap()
        .anonymous_ballot_rate_limiter =
        super::limits::RateLimiter::new_without_refill_for_tests(std::num::NonZeroU32::MIN);
    let submit = route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_POLL_SUBMIT;
    let router = axum::Router::new()
        .route(
            submit.path(),
            axum::routing::post(super::handler_gov_application_ballot_submit),
        )
        .with_state(app.clone());
    let body = Body::from_stream(futures::stream::poll_fn(
        |_| -> std::task::Poll<Option<Result<axum::body::Bytes, std::io::Error>>> {
            panic!("disabled endpoint read a body")
        },
    ));
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(submit.path())
        .header(
            axum::http::header::CONTENT_TYPE,
            crate::utils::NORITO_MIME_TYPE,
        )
        .body(body)
        .unwrap();
    assert_eq!(
        router.oneshot(request).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert!(
        app.anonymous_ballot_rate_limiter
            .allow(super::ANONYMOUS_BALLOT_INGRESS_RATE_KEY)
            .await
    );
}
