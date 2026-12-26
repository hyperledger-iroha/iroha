// HTTP regressions for the production owner-input route composition.
mod owner_prf_mounted_tests {
    use super::*;
    use crate::tests_runtime_handlers::{app_auth_test_guard, signed_network_app_headers};
    use axum::{Router, body::Body, http::Uri};
    use iroha_torii_shared::route_catalog::{EnabledFeatures, RouteCatalog};

    fn mounted_router(app: SharedAppState, body_limit: usize) -> Router {
        use route_catalog::application_api as routes;
        let mut builder = RouterBuilder::new(
            app.clone(),
            RouteCatalog::new(&[
                routes::SPACE_DIRECTORY_MANIFESTS_POST,
                routes::SPACE_DIRECTORY_MANIFESTS_REVOKE_POST,
                routes::RAM_LFE_PROGRAMS_BY_PROGRAM_ID_EXECUTE_POST,
                routes::RAM_LFE_RECEIPTS_VERIFY_POST,
                routes::RAM_LFE_TAIRA_AFFINE_POST,
                routes::ACCOUNTS_BY_ACCOUNT_ID_IDENTIFIERS_CLAIM_RECEIPT_POST,
                routes::IDENTIFIERS_RESOLVE_POST,
            ]),
            EnabledFeatures::new(&["app_api"]),
        )
        .expect("current application compute route catalog");
        add_authenticated_application_compute_routes(&mut builder, &(app), body_limit);
        let (router, _) = builder
            .finish()
            .expect("all compute routes retain declared authentication");
        router.with_state(app)
    }

    async fn send(
        router: &Router,
        method: Method,
        uri: &Uri,
        headers: HeaderMap,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri.clone())
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .expect("original HTTP request");
        request.headers_mut().extend(headers);
        request
            .extensions_mut()
            .insert(crate::loopback_connect_info());
        let response = router
            .clone()
            .oneshot(request)
            .await
            .expect("mounted route response");
        let status = response.status();
        let body = http_body_util::BodyExt::collect(response.into_body())
            .await
            .expect("complete response body")
            .to_bytes()
            .to_vec();
        (status, body)
    }

    #[tokio::test]
    async fn taira_affine_requires_an_authenticated_bounded_request_on_taira() {
        use crate::tests_runtime_handlers::{mk_native_app_state_for_chain, world_with_account};
        use iroha_torii_shared::ram_lfe::TairaAffineRequest;

        let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let key = checked_torii_test_ed25519_keypair(0x62, "Taira affine route request");
        let owner = iroha_data_model::account::AccountId::new(key.public_key().clone());
        let app = mk_native_app_state_for_chain(world_with_account(&owner), "other".into());
        let router = mounted_router(app.clone(), 16_384);
        let uri = "/v1/ram-lfe/taira/affine".parse().unwrap();
        let body = norito::json::to_vec(&TairaAffineRequest {
            network_id: *app.state.network_id_ref(),
            challenge: "ab".repeat(32),
        })
        .unwrap();
        assert!(body.len() <= crate::ram_lfe_taira::MAX_BODY_BYTES);
        let (status, _) = send(&router, Method::POST, &uri, HeaderMap::new(), body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let signed = |bytes: &[u8]| {
            signed_network_app_headers(
                app.state.network_id_ref(),
                &owner,
                &key,
                &Method::POST,
                &uri,
                bytes,
            )
        };
        let oversized = vec![b' '; crate::ram_lfe_taira::MAX_BODY_BYTES + 1];
        let (status, _) = send(&router, Method::POST, &uri, signed(&oversized), oversized).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let (status, error) = send(&router, Method::POST, &uri, signed(&body), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&error).contains("ram_lfe_taira_only"));
    }

    #[tokio::test]
    #[ignore = "full-size N32768 q6 evaluation through the signed Torii route"]
    async fn taira_affine_signed_route_checks_opening_and_rejects_replay() {
        use crate::tests_runtime_handlers::{mk_native_app_state_for_chain, world_with_account};
        use iroha_data_model::account::address::ChainDiscriminantGuard;
        use iroha_torii_shared::{
            TAIRA_CHAIN_DISCRIMINANT, TAIRA_CHAIN_ID,
            ram_lfe::{TairaAffineRequest, TairaAffineResponse},
        };

        let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let key = checked_torii_test_ed25519_keypair(0x63, "Taira affine signed evaluation");
        let owner = iroha_data_model::account::AccountId::new(key.public_key().clone());
        let app = mk_native_app_state_for_chain(world_with_account(&owner), TAIRA_CHAIN_ID.into());
        let router = mounted_router(app.clone(), 16_384);
        // Build the shared test configuration before scoping the Taira
        // address prefix to signing and serving the HTTP requests.
        let _prefix = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
        let uri = "/v1/ram-lfe/taira/affine".parse().unwrap();
        let challenge = [0x42; 32];
        let request = TairaAffineRequest {
            network_id: *app.state.network_id_ref(),
            challenge: hex::encode(challenge),
        };
        let body = norito::json::to_vec(&request).unwrap();
        let headers = signed_network_app_headers(
            &request.network_id,
            &owner,
            &key,
            &Method::POST,
            &uri,
            &body,
        );
        let (status, response) =
            send(&router, Method::POST, &uri, headers.clone(), body.clone()).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&response)
        );
        let result: TairaAffineResponse = norito::json::from_slice(&response).unwrap();
        let expected = iroha_crypto::ram_lfe::expected_taira_affine(&challenge);
        assert_eq!(result.network_id, request.network_id);
        assert_eq!(result.challenge, request.challenge);
        assert_eq!(
            result.profile_identity,
            hex::encode(expected.profile_identity)
        );
        assert_eq!(result.output, expected.output);
        assert_eq!(result.output_level, expected.output_level);
        assert_eq!(result.galois_applications, expected.galois_applications);
        assert!(!result.production_qualified);
        let (status, _) = send(&router, Method::POST, &uri, headers, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn taira_bfv_registered_programs_execute_and_verify_only_for_the_signed_owner() {
        use crate::tests_runtime_handlers::{mk_native_app_state_for_chain, world_with_account};
        use iroha_crypto::ram_lfe::{
            HiddenRamFheInstruction, HiddenRamFheProgram, bfv_affine_policy_commitment,
            bfv_programmed_policy_commitment_with_program, encrypt_taira_bfv_input,
            taira_bfv_key_material, try_bfv_programmed_public_parameters_with_program,
        };
        use iroha_torii_shared::TAIRA_CHAIN_ID;

        let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let owner_key = checked_torii_test_ed25519_keypair(0x65, "Taira program owner");
        let owner = AccountId::new(owner_key.public_key().clone());
        let other_key = checked_torii_test_ed25519_keypair(0x66, "Taira non-owner");
        let other = AccountId::new(other_key.public_key().clone());
        let signer = identifier_attestation_signer(0x67);
        let wrong_chain = mk_native_app_state_for_chain(world_with_account(&owner), "other".into());
        assert_eq!(
            ram_lfe_execution_body_limit(&wrong_chain),
            OWNER_EXECUTE_MAX_BODY_BYTES
        );

        // A non-default tape makes accidental execution of a built-in program observable.
        let mut builder = HiddenRamFheProgram::builder().unwrap();
        for instruction in [
            HiddenRamFheInstruction::LoadInput(0, 1),
            HiddenRamFheInstruction::LoadInput(1, 2),
            HiddenRamFheInstruction::Add(2, 0, 1),
            HiddenRamFheInstruction::Output(2),
        ] {
            builder.push(instruction).unwrap();
        }
        let hidden_program = builder.finish().unwrap();

        for (name, programmed) in [("taira_affine", false), ("taira_programmed", true)] {
            let program_id: RamLfeProgramId = name.parse().unwrap();
            let aad = identifier_resolution::program_id_bytes(&program_id);
            let secret = &TEST_IDENTIFIER_SECRET;
            let (encryption, opening, relinearization_key) =
                taira_bfv_key_material(TAIRA_CHAIN_ID, 63, secret, &aad).unwrap();
            let parameters = encryption.parameters;
            let ciphertext =
                encrypt_taira_bfv_input(TAIRA_CHAIN_ID, &encryption, b"public fixture").unwrap();
            let commitment = if programmed {
                let public = try_bfv_programmed_public_parameters_with_program(
                    encryption,
                    iroha_crypto::BfvEvaluationKeyBundle {
                        relinearization_key,
                        rotation_keys: Vec::new(),
                        galois_keys: Vec::new(),
                        bootstrap_key: None,
                    },
                    &hidden_program,
                    RamLfeVerificationMode::Signed,
                    None,
                )
                .unwrap();
                bfv_programmed_policy_commitment_with_program(
                    secret,
                    &norito::encode_canonical(&public).unwrap(),
                    &hidden_program,
                )
            } else {
                bfv_affine_policy_commitment(
                    secret,
                    &norito::encode_canonical(&encryption).unwrap(),
                )
            }
            .unwrap();
            let mut program = RamLfeProgramPolicy::new(
                program_id.clone(),
                owner.clone(),
                commitment.backend,
                RamLfeVerificationMode::Signed,
                commitment,
                signer.public_key().clone(),
            );
            let resolver = Arc::new(identifier_resolution::IdentifierResolutionService::new());
            resolver
                .register_program_runtime(
                    program_id.clone(),
                    iroha_crypto::RamLfeSecret::try_from(secret.to_vec()).unwrap(),
                    hidden_program.clone(),
                    signer.clone(),
                    Some(30_000),
                )
                .unwrap();
            let mut app =
                mk_native_app_state_for_chain(world_with_account(&owner), TAIRA_CHAIN_ID.into());
            Arc::get_mut(&mut app).unwrap().identifier_resolver = Some(resolver.clone());
            {
                let mut block =
                    app.state
                        .block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
                let mut tx = block.transaction();
                iroha_data_model::isi::Register::account(Account::new(other.clone()))
                    .execute(&owner, &mut tx)
                    .unwrap();
                RegisterRamLfeProgramPolicy {
                    policy: program.clone(),
                }
                .execute(&owner, &mut tx)
                .unwrap();
                ActivateRamLfeProgramPolicy {
                    program_id: program_id.clone(),
                }
                .execute(&owner, &mut tx)
                .unwrap();
                tx.apply();
                block.commit_world_overlay_for_testing().unwrap();
            }
            program.active = true;
            let uri: Uri = format!("/v1/ram-lfe/programs/{program_id}/execute")
                .parse()
                .unwrap();
            let body = norito::json::to_vec(&norito::json!({
                "input_ciphertext_hex": (hex::encode_upper(&ciphertext))
            }))
            .unwrap();
            let limit = ram_lfe_execution_body_limit(&app);
            assert!(body.len() > OWNER_EXECUTE_MAX_BODY_BYTES && body.len() <= limit);
            // Even the same enrolled runtime and policy cannot enable a different chain.
            assert!(
                identifier_resolution::taira_bfv::execute(
                    &wrong_chain,
                    &resolver,
                    &program,
                    body.clone().into()
                )
                .await
                .is_err()
            );
            let router = mounted_router(app.clone(), limit * 2);
            let (status, _) = send(
                &router,
                Method::POST,
                &uri,
                HeaderMap::new(),
                vec![b' '; limit + 1],
            )
            .await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let smaller = mounted_router(app.clone(), OWNER_EXECUTE_MAX_BODY_BYTES);
            let (status, _) =
                send(&smaller, Method::POST, &uri, HeaderMap::new(), body.clone()).await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let sign = |path: &Uri, bytes: &[u8]| {
                signed_network_app_headers(
                    app.state.network_id_ref(),
                    &owner,
                    &owner_key,
                    &Method::POST,
                    path,
                    bytes,
                )
            };
            let unauthorized = signed_network_app_headers(
                app.state.network_id_ref(),
                &other,
                &other_key,
                &Method::POST,
                &uri,
                &body,
            );
            let (status, _) = send(&router, Method::POST, &uri, unauthorized, body.clone()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let malformed = br#"{"input_ciphertext_hex":"00"}"#.to_vec();
            let (status, _) = send(
                &router,
                Method::POST,
                &uri,
                sign(&uri, &malformed),
                malformed,
            )
            .await;
            assert!(status.is_client_error());
            let headers = sign(&uri, &body);
            let (status, response) =
                send(&router, Method::POST, &uri, headers.clone(), body.clone()).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "{}",
                String::from_utf8_lossy(&response)
            );
            let executed: routing::RamLfeExecuteResponseDto =
                norito::json::from_slice(&response).unwrap();
            let (status, _) = send(&router, Method::POST, &uri, headers, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(executed.backend, program.backend.as_str());
            assert_eq!(executed.associated_data_hash, Hash::new(&aad).to_string());
            let output = hex::decode(&executed.opaque_output).unwrap();
            let encrypted: iroha_crypto::BfvIdentifierCiphertext =
                norito::decode_canonical(&output).expect("canonical encrypted output frame");
            if programmed {
                assert_eq!(encrypted.slots.len(), 1);
                let opened =
                    iroha_crypto::decrypt(&parameters, &opening, &encrypted.slots[0]).unwrap();
                assert_eq!(opened[0], u64::from(b'p') + u64::from(b'u'));
            } else {
                assert_eq!(encrypted.slots.len(), 32);
            }
            let payload = &executed.receipt.payload;
            assert_eq!(
                payload.input_ciphertext_hash,
                Hash::new(&ciphertext).to_string()
            );
            assert_eq!(
                payload.output_ciphertext_hash,
                ram_lfe_output_hash(&output).to_string()
            );
            assert_eq!(payload.output_hash, executed.output_hash);
            assert_eq!(payload.expires_at_ms, Some(payload.executed_at_ms + 30_000));

            let verify: Uri = "/v1/ram-lfe/receipts/verify".parse().unwrap();
            for (output_hex, matches) in [(executed.opaque_output, true), ("00".to_owned(), false)]
            {
                let body = norito::json::to_vec(&norito::json!({
                    "receipt": (executed.receipt.clone()),
                    "output_hex": (output_hex)
                }))
                .unwrap();
                let (status, response) =
                    send(&router, Method::POST, &verify, sign(&verify, &body), body).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "{}",
                    String::from_utf8_lossy(&response)
                );
                let verified: routing::RamLfeReceiptVerifyResponseDto =
                    norito::json::from_slice(&response).unwrap();
                assert_eq!(verified.output_hash_matches, Some(matches));
                assert_eq!(verified.valid, matches, "{:?}", verified.error);
            }
        }
    }

    #[tokio::test]
    async fn owner_routes_consume_one_nonce_and_preserve_original_opening_for_distinct_beneficiary()
    {
        let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let (app, owner, signer, policy, program) = registered_hkdf_identifier_app(0x52);
        let owner_key = checked_torii_test_ed25519_keypair(0x52, "mounted owner request key");
        let beneficiary = checked_torii_test_account_id(0x54, "distinct claim beneficiary");
        assert_ne!(owner, beneficiary);
        let uaid = UniversalAccountId::from_hash(Hash::new(b"mounted-owner-claim-beneficiary"));
        {
            let mut block = app
                .state
                .block(BlockHeader::new(nonzero!(2_u64), None, None, 0, 0));
            let mut tx = block.transaction();
            iroha_data_model::isi::Register::account(
                Account::new(beneficiary.clone()).with_uaid(Some(uaid)),
            )
            .execute(&owner, &mut tx)
            .expect("seed independent universal beneficiary account and UAID");
            tx.apply();
            block
                .commit_world_overlay_for_testing()
                .expect("commit beneficiary fixture");
        }
        let router = mounted_router(app.clone(), 16_384);
        let execute_uri: Uri = format!("/v1/ram-lfe/programs/{}/execute", program.program_id)
            .parse()
            .unwrap();
        // Whitespace is deliberately part of the signed original body.
        let execute_body = format!(
            " \n{{\"normalized_input\":\"alice\",\"input_nonce\":\"{}\"}}\n",
            "a".repeat(64)
        )
        .into_bytes();
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &owner,
            &owner_key,
            &Method::POST,
            &execute_uri,
            &execute_body,
        );
        let (status, body) = send(
            &router,
            Method::POST,
            &execute_uri,
            headers.clone(),
            execute_body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let executed: routing::RamLfeExecuteResponseDto = norito::json::from_slice(&body).unwrap();
        assert_eq!(executed.program_id, program.program_id.to_string());
        let (status, _) = send(&router, Method::POST, &execute_uri, headers, execute_body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "the original nonce must still reject replay"
        );

        let verify: Uri = "/v1/ram-lfe/receipts/verify".parse().unwrap();
        let verify_body = norito::json::to_vec(&routing::RamLfeReceiptVerifyRequestDto {
            receipt: executed.receipt.into_signed_receipt().unwrap(),
            output_hex: Some(executed.opaque_output),
        })
        .unwrap();
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &owner,
            &owner_key,
            &Method::POST,
            &verify,
            &verify_body,
        );
        let (status, body) = send(&router, Method::POST, &verify, headers, verify_body).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let verified: routing::RamLfeReceiptVerifyResponseDto =
            norito::json::from_slice(&body).unwrap();
        assert_eq!(verified.output_hash_matches, Some(true));
        assert!(verified.valid, "{:?}", verified.error);

        let claim_uri: Uri = format!("/v1/accounts/{beneficiary}/identifiers/claim-receipt")
            .parse()
            .unwrap();
        let mut request = routing::IdentifierResolveRequestDto {
            phase: "prepare".to_owned(),
            policy_id: policy.id.to_string(),
            normalized_input: "alice".to_owned(),
            input_nonce: "b".repeat(64),
            output_opening: None,
            phone_retail_canonicality: None,
        };
        let body = norito::json::to_vec(&request).unwrap();
        let beneficiary_key = checked_torii_test_ed25519_keypair(0x54, "beneficiary request key");
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &beneficiary,
            &beneficiary_key,
            &Method::POST,
            &claim_uri,
            &body,
        );
        let (status, _) = send(&router, Method::POST, &claim_uri, headers, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the beneficiary cannot substitute for the policy owner"
        );
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &owner,
            &owner_key,
            &Method::POST,
            &claim_uri,
            &body,
        );
        let (status, body) = send(&router, Method::POST, &claim_uri, headers, body).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
        let prepared: routing::IdentifierPrfPrepareResponseDto =
            norito::json::from_slice(&body).unwrap();
        assert_eq!(prepared.account_id, beneficiary.to_string());
        assert_eq!(prepared.uaid, uaid.to_string());
        prepared
            .output_opening
            .verify_signature(signer.public_key())
            .unwrap();

        request.phase = "claim".to_owned();
        request.output_opening = Some(prepared.output_opening.clone());
        let body = norito::json::to_vec(&request).unwrap();
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &owner,
            &owner_key,
            &Method::POST,
            &claim_uri,
            &body,
        );
        let (status, bytes) = send(&router, Method::POST, &claim_uri, headers, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&bytes)
        );
        let receipt: routing::IdentifierResolveResponseDto =
            norito::json::from_slice(&bytes).unwrap();
        assert_eq!(receipt.payload.account_id, beneficiary.to_string());
        assert_eq!(receipt.payload.uaid, uaid.to_string());
        assert_eq!(
            receipt.payload.opening.signature,
            hex::encode(prepared.output_opening.signature.payload())
        );
        assert_eq!(
            receipt.payload.opening.payload.opened_at_ms,
            prepared.output_opening.payload.opened_at_ms
        );
        assert_eq!(
            receipt.payload.opening.payload.expires_at_ms,
            prepared.output_opening.payload.expires_at_ms
        );
        assert_eq!(
            receipt.payload.opening.payload.input_ciphertext_hash,
            prepared
                .output_opening
                .payload
                .input_ciphertext_hash
                .to_string()
        );

        let resolve_uri: Uri = "/v1/identifiers/resolve".parse().unwrap();
        let headers = signed_network_app_headers(
            app.state.network_id_ref(),
            &owner,
            &owner_key,
            &Method::POST,
            &resolve_uri,
            &body,
        );
        let (status, bytes) = send(&router, Method::POST, &resolve_uri, headers, body).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "a prospective receipt has no admitted claim: {}",
            String::from_utf8_lossy(&bytes)
        );
    }

    #[tokio::test]
    async fn owner_routes_reject_unsigned_substituted_and_oversized_requests() {
        let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
        let (app, owner, _, _, program) = registered_hkdf_identifier_app(0x62);
        let owner_key = checked_torii_test_ed25519_keypair(0x62, "mounted bounded owner key");
        let router = mounted_router(app.clone(), 16_384);
        for uri in [
            format!("/v1/ram-lfe/programs/{}/execute", program.program_id),
            format!("/v1/accounts/{owner}/identifiers/claim-receipt"),
            "/v1/identifiers/resolve".to_owned(),
        ] {
            let uri: Uri = uri.parse().unwrap();
            let malformed = b"not-json".to_vec();
            let (status, _) = send(
                &router,
                Method::POST,
                &uri,
                HeaderMap::new(),
                malformed.clone(),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "unsigned bytes must be rejected before JSON decoding"
            );
            let headers = signed_network_app_headers(
                app.state.network_id_ref(),
                &owner,
                &owner_key,
                &Method::POST,
                &uri,
                &malformed,
            );
            let (status, _) = send(
                &router,
                Method::POST,
                &uri,
                headers,
                b"changed-body".to_vec(),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "a body substitution must invalidate its signature"
            );
            let other_uri: Uri = "/v1/not-the-signed-target".parse().unwrap();
            let foreign_network = iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed(
                    [0xed; Hash::LENGTH],
                )),
            );
            assert_ne!(&foreign_network, app.state.network_id_ref());
            for headers in [
                signed_network_app_headers(
                    app.state.network_id_ref(),
                    &owner,
                    &owner_key,
                    &Method::POST,
                    &other_uri,
                    &malformed,
                ),
                signed_network_app_headers(
                    app.state.network_id_ref(),
                    &owner,
                    &owner_key,
                    &Method::GET,
                    &uri,
                    &malformed,
                ),
                signed_network_app_headers(
                    &foreign_network,
                    &owner,
                    &owner_key,
                    &Method::POST,
                    &uri,
                    &malformed,
                ),
            ] {
                let (status, _) =
                    send(&router, Method::POST, &uri, headers, malformed.clone()).await;
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "method, target and network are part of the original signature"
                );
            }
            let (status, _) = send(&router, Method::GET, &uri, HeaderMap::new(), malformed).await;
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
            let (status, _) = send(
                &router,
                Method::POST,
                &uri,
                HeaderMap::new(),
                vec![b'x'; 16_385],
            )
            .await;
            assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
            let smaller = mounted_router(app.clone(), 32);
            let (status, _) = send(
                &smaller,
                Method::POST,
                &uri,
                HeaderMap::new(),
                vec![b'x'; 33],
            )
            .await;
            assert_eq!(
                status,
                StatusCode::PAYLOAD_TOO_LARGE,
                "the configured smaller body limit must survive mounting"
            );
            let larger = mounted_router(app.clone(), 32_768);
            let route_limit = if uri.path().ends_with("/execute") {
                OWNER_EXECUTE_MAX_BODY_BYTES
            } else {
                IDENTIFIER_OWNER_MAX_BODY_BYTES
            };
            let (status, _) = send(
                &larger,
                Method::POST,
                &uri,
                HeaderMap::new(),
                vec![b'x'; route_limit + 1],
            )
            .await;
            assert_eq!(
                status,
                StatusCode::PAYLOAD_TOO_LARGE,
                "a larger configured limit must not weaken the owner-input bound"
            );
        }
    }
}
