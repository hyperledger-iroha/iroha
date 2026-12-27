// Exact native enrollment reads used by durable application onboarding.
#[tokio::test]
async fn fee_enrollment_point_read_observes_native_revocation_and_exact_registrar_scope() {
    use iroha_data_model::isi::nexus::{
        EnrollFeeSponsorBeneficiary, UnenrollFeeSponsorBeneficiary,
    };
    use iroha_data_model::nexus::FeeSponsorEnrollmentKey;
    use iroha_torii_shared::{FeeSponsorEnrollmentByIdRequest, FeeSponsorEnrollmentByIdResponse};

    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let sponsor_key = checked_torii_test_ed25519_keypair(0xd1, "enrollment sponsor");
    let registrar_key = checked_torii_test_ed25519_keypair(0xd2, "enrollment registrar");
    let beneficiary_key = checked_torii_test_ed25519_keypair(0xd3, "enrollment beneficiary");
    let sponsor = AccountId::new(sponsor_key.public_key().clone());
    let registrar = AccountId::new(registrar_key.public_key().clone());
    let beneficiary = AccountId::new(beneficiary_key.public_key().clone());
    let domain = Domain::new(DomainId::try_new("enrollment", "universal").unwrap()).build(&sponsor);
    let accounts = [&sponsor, &registrar, &beneficiary]
        .into_iter()
        .map(|id| Account::new(id.clone()).build(id));
    let app =
        mk_app_state_for_tests_with_world(iroha_core::state::World::with([domain], accounts, []));
    let program = FeeSponsorProgramId::new(sponsor.clone(), "lab".parse().unwrap());
    let unrelated = FeeSponsorProgramId::new(sponsor.clone(), "other".parse().unwrap());
    register_fee_sponsor_program_for_test(&app, &(program));
    register_fee_sponsor_program_for_test(&app, &(unrelated));
    let expected_key = FeeSponsorEnrollmentKey {
        program_id: program.clone(),
        beneficiary: beneficiary.clone(),
    };
    let method = axum::http::Method::POST;
    let uri: axum::http::Uri = route_catalog::fees::SPONSOR_ENROLLMENT_BY_ID_PATH
        .parse()
        .unwrap();
    let body = norito::json::to_vec(&FeeSponsorEnrollmentByIdRequest::new(
        &program,
        &beneficiary,
    ))
    .unwrap();

    // A signature alone, beneficiary identity, or an unrelated program grant is insufficient.
    grant_account_permissions_for_test(
        &app,
        &registrar,
        [
            Permission::from(CanReadAllLedgerData),
            onboarding_fee_sponsor_enrollment_permission(&unrelated),
        ],
    );
    for (caller, keypair) in [
        (&registrar, &registrar_key),
        (&beneficiary, &beneficiary_key),
    ] {
        let headers = signed_app_headers(caller, keypair, &method, &uri, &body);
        let response = handler_fee_sponsor_enrollment_by_id(
            State(app.clone()),
            method.clone(),
            uri.clone(),
            headers,
            body.clone().into(),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let unsigned = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        HeaderMap::new(),
        body.clone().into(),
    )
    .await
    .unwrap();
    assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);
    grant_account_permissions_for_test(
        &app,
        &registrar,
        [onboarding_fee_sponsor_enrollment_permission(&program)],
    );

    // Both admitted callers see explicit absent -> present -> absent after native writes.
    for enrolled in [false, true, false] {
        if enrolled
            || app
                .state
                .world_view()
                .fee_sponsor_enrollments()
                .get(&expected_key)
                .is_some()
        {
            let header = BlockHeader::new(
                NonZeroU64::new(next_block_height(&app)).unwrap(),
                None,
                None,
                0,
                0,
            );
            let mut block = app.state.block(header);
            let mut transaction = block.transaction();
            if enrolled {
                EnrollFeeSponsorBeneficiary {
                    program_id: program.clone(),
                    beneficiary: beneficiary.clone(),
                }
                .execute(&sponsor, &mut transaction)
                .unwrap();
            } else {
                UnenrollFeeSponsorBeneficiary {
                    program_id: program.clone(),
                    beneficiary: beneficiary.clone(),
                }
                .execute(&sponsor, &mut transaction)
                .unwrap();
            }
            transaction.apply();
            block.commit_world_overlay_for_testing().unwrap();
        }
        // Enrollment opens both views for this beneficiary and program only.
        // The registrar can read enrollment records, but neither program view.
        {
            let world = app.state.world_view();
            for read in [
                FeeSponsorProgramRead::Lifecycle,
                FeeSponsorProgramRead::Effective,
            ] {
                assert_eq!(
                    can_read_private_fee_sponsor_program(&world, &beneficiary, &program, read)
                        .unwrap(),
                    enrolled
                );
                assert!(
                    !can_read_private_fee_sponsor_program(&world, &beneficiary, &unrelated, read)
                        .unwrap()
                );
                assert!(
                    !can_read_private_fee_sponsor_program(&world, &registrar, &program, read)
                        .unwrap()
                );
                assert_eq!(
                    can_read_private_fee_sponsor_program(&world, &sponsor, &program, read).unwrap(),
                    read == FeeSponsorProgramRead::Lifecycle
                );
            }
        }
        for (caller, keypair) in [(&sponsor, &sponsor_key), (&registrar, &registrar_key)] {
            let headers = signed_app_headers(caller, keypair, &method, &uri, &body);
            let response = handler_fee_sponsor_enrollment_by_id(
                State(app.clone()),
                method.clone(),
                uri.clone(),
                headers,
                body.clone().into(),
            )
            .await
            .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            let observed: FeeSponsorEnrollmentByIdResponse =
                norito::json::from_slice(&bytes).unwrap();
            assert_eq!(observed.key, expected_key);
            assert_eq!(observed.enrollment.is_some(), enrolled);
            if let Some(row) = observed.enrollment {
                assert_eq!(row.key, expected_key);
                assert!(row.enrolled_at_height > 0);
            }
        }
    }
    // Revoking the exact registrar grant takes effect in the current read view.
    let header = BlockHeader::new(
        NonZeroU64::new(next_block_height(&app)).unwrap(),
        None,
        None,
        0,
        0,
    );
    let mut block = app.state.block(header);
    let mut transaction = block.transaction();
    assert!(
        transaction
            .world_mut_for_testing()
            .remove_account_permission(
                &registrar,
                &onboarding_fee_sponsor_enrollment_permission(&program)
            )
    );
    transaction.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let headers = signed_app_headers(&registrar, &registrar_key, &method, &uri, &body);
    let response = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        headers,
        body.clone().into(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let missing_program = FeeSponsorProgramId::new(sponsor.clone(), "missing".parse().unwrap());
    let absent_program_body = norito::json::to_vec(&FeeSponsorEnrollmentByIdRequest::new(
        &missing_program,
        &beneficiary,
    ))
    .unwrap();
    let headers = signed_app_headers(&sponsor, &sponsor_key, &method, &uri, &absent_program_body);
    let response = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        headers,
        absent_program_body.into(),
    )
    .await
    .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "missing program must not be an absent enrollment"
    );
    for malformed in [
        format!(r#"{{"program_id":"{program} ","beneficiary":"{beneficiary}"}}"#),
        format!(r#"{{"program_id":"{program}","beneficiary":" {beneficiary}"}}"#),
        format!(r#"{{"program_id":"{program}","beneficiary":"{beneficiary}","extra":true}}"#),
        format!(
            r#"{{"program_id":"{program}","beneficiary":"{beneficiary}","beneficiary":"{beneficiary}"}}"#
        ),
    ] {
        let headers =
            signed_app_headers(&sponsor, &sponsor_key, &method, &uri, malformed.as_bytes());
        let response = handler_fee_sponsor_enrollment_by_id(
            State(app.clone()),
            method.clone(),
            uri.clone(),
            headers,
            malformed.into_bytes().into(),
        )
        .await
        .unwrap_or_else(IntoResponse::into_response);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn private_program_lookup_checks_sponsor_scope_before_disclosing_existence() {
    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let sponsor_key = checked_torii_test_ed25519_keypair(0xde, "program sponsor");
    let reader_key = checked_torii_test_ed25519_keypair(0xdf, "program reader");
    let sponsor = AccountId::new(sponsor_key.public_key().clone());
    let reader = AccountId::new(reader_key.public_key().clone());
    let program = FeeSponsorProgramId::new(sponsor.clone(), "private".parse().unwrap());
    let method = axum::http::Method::POST;
    let uri: axum::http::Uri = "/v1/fee-sponsor-programs/by-id".parse().unwrap();
    let body = norito::json::to_vec(&FeeSponsorProgramByIdRequest::new(&program)).unwrap();
    for private in [false, true] {
        let accounts = [&sponsor, &reader]
            .into_iter()
            .map(|id| Account::new(id.clone()).build(id));
        let world = iroha_core::state::World::with([], accounts, []);
        let app =
            crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(world, private);
        grant_account_permissions_for_test(
            &app,
            &reader,
            [
                Permission::from(CanReadAllLedgerData),
                Permission::from(CanManageFeeSponsorProgram {
                    sponsor: reader.clone(),
                }),
            ],
        );
        for (caller, key, manager) in [
            (&reader, &reader_key, false),
            (&sponsor, &sponsor_key, false),
            (&reader, &reader_key, true),
        ] {
            if manager {
                grant_account_permissions_for_test(
                    &app,
                    &reader,
                    [Permission::from(CanManageFeeSponsorProgram {
                        sponsor: sponsor.clone(),
                    })],
                );
            }
            let headers = crate::tests_runtime_handlers::signed_network_app_headers(
                app.state.network_id_ref(),
                caller,
                key,
                &method,
                &uri,
                &body,
            );
            let response = handler_fee_sponsor_program_by_id(
                State(app.clone()),
                method.clone(),
                uri.clone(),
                headers,
                body.clone().into(),
            )
            .await
            .unwrap();
            let expected = if private && caller != &sponsor && !manager {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::NOT_FOUND
            };
            assert_eq!(response.status(), expected);
        }
    }
}

#[tokio::test]
async fn effective_private_program_requires_signed_exact_enrollment_even_for_managers() {
    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let sponsor_key = checked_torii_test_ed25519_keypair(0xe0, "private sponsor");
    let manager_key = checked_torii_test_ed25519_keypair(0xe1, "private manager");
    let sponsor = AccountId::new(sponsor_key.public_key().clone());
    let manager = AccountId::new(manager_key.public_key().clone());
    let program = FeeSponsorProgramId::new(sponsor.clone(), "private".parse().unwrap());
    let uri: Uri = route_catalog::fees::SPONSOR_PROGRAM_EFFECTIVE_PATH
        .parse()
        .unwrap();
    let body = norito::json::to_vec(&FeeSponsorProgramByIdRequest::new(&program)).unwrap();
    for private in [false, true] {
        let accounts = [&sponsor, &manager]
            .into_iter()
            .map(|id| Account::new(id.clone()).build(id));
        let world = iroha_core::state::World::with([], accounts, []);
        let app =
            crate::tests_runtime_handlers::app_with_root_scope_for_handler_test(world, private);
        grant_account_permissions_for_test(
            &app,
            &manager,
            [
                Permission::from(CanManageFeeSponsorProgram {
                    sponsor: sponsor.clone(),
                }),
                Permission::from(CanReadAllLedgerData),
            ],
        );
        let read = |headers: HeaderMap| {
            handler_fee_sponsor_program_effective(
                State(app.clone()),
                Method::POST,
                uri.clone(),
                headers,
                body.clone().into(),
            )
        };
        assert_eq!(
            read(HeaderMap::new()).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        for (caller, key) in [(&sponsor, &sponsor_key), (&manager, &manager_key)] {
            let headers = crate::tests_runtime_handlers::signed_network_app_headers(
                app.state.network_id_ref(),
                caller,
                key,
                &Method::POST,
                &uri,
                &body,
            );
            assert_eq!(read(headers).await.unwrap().status(), StatusCode::FORBIDDEN);
        }
        let other_uri = route_catalog::fees::SPONSOR_PROGRAM_BY_ID_PATH
            .parse()
            .unwrap();
        let headers = crate::tests_runtime_handlers::signed_network_app_headers(
            app.state.network_id_ref(),
            &sponsor,
            &sponsor_key,
            &Method::POST,
            &other_uri,
            &body,
        );
        let substituted = read(headers)
            .await
            .unwrap_or_else(IntoResponse::into_response);
        assert_eq!(substituted.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn fee_enrollment_point_read_rejects_expired_replayed_and_substituted_authentication() {
    use iroha_torii_shared::{FeeSponsorEnrollmentByIdRequest, FeeSponsorEnrollmentByIdResponse};

    let _guard = app_auth_test_guard(crate::app_auth::CanonicalRequestAuthConfig::default());
    let sponsor_key = checked_torii_test_ed25519_keypair(0xd4, "enrollment auth sponsor");
    let sponsor = AccountId::new(sponsor_key.public_key().clone());
    let beneficiary = AccountId::new(
        checked_torii_test_ed25519_keypair(0xd5, "future enrollment beneficiary")
            .public_key()
            .clone(),
    );
    let app = mk_app_state_for_tests_with_world(world_with_account(&sponsor));
    let program = FeeSponsorProgramId::new(sponsor.clone(), "lab".parse().unwrap());
    register_fee_sponsor_program_for_test(&app, &(program));
    let method = axum::http::Method::POST;
    let uri: axum::http::Uri = route_catalog::fees::SPONSOR_ENROLLMENT_BY_ID_PATH
        .parse()
        .unwrap();
    let body = norito::json::to_vec(&FeeSponsorEnrollmentByIdRequest::new(
        &program,
        &beneficiary,
    ))
    .unwrap();
    let headers = signed_app_headers(&sponsor, &sponsor_key, &method, &uri, &body);
    let response = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        headers.clone(),
        body.clone().into(),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let observed: FeeSponsorEnrollmentByIdResponse = norito::json::from_slice(&bytes).unwrap();
    assert_eq!(observed.key.program_id, program);
    assert_eq!(observed.key.beneficiary, beneficiary);
    assert!(
        observed.enrollment.is_none(),
        "a future beneficiary is exactly absent in an existing program"
    );
    let replay = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        headers,
        body.clone().into(),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);

    let mut expired = signed_app_headers(&sponsor, &sponsor_key, &method, &uri, &body);
    let timestamp_ms = 1;
    let nonce = expired.get(crate::HEADER_NONCE).unwrap().to_str().unwrap();
    let message = crate::canonical_network_request_signature_message(
        app.state.network_id_ref(),
        &method,
        &uri,
        &body,
        timestamp_ms,
        nonce,
    )
    .unwrap();
    let signature = iroha_crypto::Signature::try_new(sponsor_key.private_key(), &message).unwrap();
    expired.insert(
        crate::HEADER_TIMESTAMP_MS,
        timestamp_ms.to_string().parse().unwrap(),
    );
    expired.insert(
        crate::HEADER_SIGNATURE,
        crate::signature_header_value(&signature)
            .unwrap()
            .parse()
            .unwrap(),
    );
    let expired = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        expired,
        body.clone().into(),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    assert_eq!(expired.status(), StatusCode::UNAUTHORIZED);

    let headers = signed_app_headers(&sponsor, &sponsor_key, &method, &uri, &body);
    let substituted =
        norito::json::to_vec(&FeeSponsorEnrollmentByIdRequest::new(&program, &sponsor)).unwrap();
    let substituted = handler_fee_sponsor_enrollment_by_id(
        State(app.clone()),
        method.clone(),
        uri.clone(),
        headers,
        substituted.into(),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    assert_eq!(substituted.status(), StatusCode::UNAUTHORIZED);
    assert!(app.state.world_view().fee_sponsor_enrollments().is_empty());
}
