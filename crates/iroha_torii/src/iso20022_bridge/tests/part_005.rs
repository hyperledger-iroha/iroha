#[test]
fn securities_profile_rejects_unknown_reference_crosswalk_values() {
    let (mut config, _reference_files) = sample_config_with_live_reference_data();
    config.profiles.push(live_securities_lifecycle_profile());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");

    let cases = [
        (
            "unknown instrument",
            SESE023_FIXTURE_XML.replace("US0378331005", "US5949181045"),
            "SctiesLeg/FinInstrmId",
            IdentifierKind::Isin,
        ),
        (
            "unknown venue MIC",
            SESE023_FIXTURE_XML.replace("XNAS", "XNYS"),
            "PlcOfSttlm/MktId",
            IdentifierKind::Mic,
        ),
        (
            "unknown settlement-party BIC",
            SESE023_FIXTURE_XML.replacen("DEUTDEFF", "TESTUS33", 1),
            "DlvrgSttlmPties/Pty/Bic",
            IdentifierKind::Bic,
        ),
    ];

    for (label, document, expected_field, expected_kind) in cases {
        let business_id = format!("SEC-INSTR-{}", label.replace(' ', "-"));
        let payload = data_pdu_with_app_header(
            &business_id,
            "sese.023.001.11",
            "securities.csd.cash",
            &document,
        );
        let parsed = parse_message("sese.023", payload.as_bytes())
            .unwrap_or_else(|err| panic!("{label} fixture must parse before lookup: {err:?}"));
        let err = match runtime.validate_profile_submission(
            profile,
            "sese.023",
            &parsed,
            payload.as_bytes(),
        ) {
            Ok(_) => panic!("{label} must fail reference-data validation"),
            Err(err) => err,
        };
        match err {
            MsgError::InvalidIdentifier { field, kind } => {
                assert_eq!(field, expected_field, "{label} field");
                assert_eq!(kind, expected_kind, "{label} kind");
            }
            other => panic!("{label} produced unexpected error: {other:?}"),
        }
    }

    assert!(
        runtime.message_status("sese.023:DVP-FIXTURE-1").is_none(),
        "rejected reference-data drift must not create a settlement record"
    );
}

#[test]
fn securities_profile_requires_sese023_ledger_crosswalk_snapshots() {
    let missing_cases = ["csd_venue_path", "securities_account_path", "cash_leg_path"];

    for missing in missing_cases {
        let (mut config, _reference_files) = sample_config_with_live_reference_data();
        match missing {
            "csd_venue_path" => config.reference_data.csd_venue_path = None,
            "securities_account_path" => config.reference_data.securities_account_path = None,
            "cash_leg_path" => config.reference_data.cash_leg_path = None,
            _ => unreachable!(),
        }
        config.profiles.push(live_securities_lifecycle_profile());
        let runtime = configured_runtime(&config);
        let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");
        let payload = data_pdu_with_app_header(
            &format!("SEC-INSTR-MISSING-{missing}"),
            "sese.023.001.11",
            "securities.csd.cash",
            SESE023_FIXTURE_XML,
        );
        let parsed = parse_message("sese.023", payload.as_bytes()).expect_value();

        let err = runtime
            .validate_profile_submission(profile, "sese.023", &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(
            matches!(err, MsgError::ValidationFailed),
            "{missing} should fail closed, got {err:?}"
        );
        assert!(
            runtime.message_status("sese.023:DVP-FIXTURE-1").is_none(),
            "missing {missing} must not create a settlement record"
        );
    }
}

#[test]
fn generic_securities_validation_cannot_skip_unconfigured_reference_data() {
    let mut config = sample_config();
    let mut profile = live_securities_lifecycle_profile();
    profile.id = "generic-securities-reference-gate".to_owned();
    profile.rail = "generic-iso20022".to_owned();
    profile.required_reference_datasets.clear();
    config.profiles.push(profile);

    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "generic-securities-reference-gate");
    let payload = data_pdu_with_app_header(
        "SEC-INSTR-MISSING-REFERENCE-DATA",
        "sese.023.001.11",
        "securities.csd.cash",
        SESE023_FIXTURE_XML,
    );
    let parsed = parse_message("sese.023", payload.as_bytes()).expect_value();

    runtime
        .validate_profile_submission(profile, "sese.023", &parsed, payload.as_bytes())
        .expect_validation_failed("unconfigured reference data must fail closed");
}

#[test]
fn securities_profile_rejects_incomplete_sese023_ledger_crosswalk_rows() {
    let cases = [
        (
            "instrument asset mapping",
            "isin_crosswalk_path",
            r#"{
                "version":"2024-05-01",
                "source":"ANNA DSB sample",
                "entries":[{"isin":"US0378331005","cusip":"037833100"}]
            }"#,
        ),
        (
            "CSD ledger domain",
            "csd_venue_path",
            r#"{
                "version":"2024-05-01",
                "source":"CSD sample",
                "entries":[{"mic":"XNAS","csd_id":"DTC"}]
            }"#,
        ),
        (
            "settlement account",
            "securities_account_path",
            r#"{
                "version":"2024-05-01",
                "source":"CSD account sample",
                "entries":[
                    {"settlement_account":"DLVRY-ACC","bic":"DEUTDEFF"},
                    {"settlement_account":"RCVG-ACC","bic":"MARKDEFF","account_id":"sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76"}
                ]
            }"#,
        ),
        (
            "cash-leg asset",
            "cash_leg_path",
            r#"{
                "version":"2024-05-01",
                "source":"CSD cash-leg sample",
                "entries":[{"currency":"USD","payment_type":"APMT"}]
            }"#,
        ),
    ];

    for (label, path_name, snapshot) in cases {
        let (mut config, _reference_files) = sample_config_with_live_reference_data();
        let replacement = write_snapshot(snapshot);
        match path_name {
            "isin_crosswalk_path" => {
                config.reference_data.isin_crosswalk_path = Some(replacement.path().to_path_buf());
            }
            "csd_venue_path" => {
                config.reference_data.csd_venue_path = Some(replacement.path().to_path_buf());
            }
            "securities_account_path" => {
                config.reference_data.securities_account_path =
                    Some(replacement.path().to_path_buf());
            }
            "cash_leg_path" => {
                config.reference_data.cash_leg_path = Some(replacement.path().to_path_buf());
            }
            _ => unreachable!(),
        }
        config.profiles.push(live_securities_lifecycle_profile());
        let runtime = configured_runtime(&config);
        let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");
        let payload = data_pdu_with_app_header(
            &format!("SEC-INSTR-INCOMPLETE-{}", label.replace(' ', "-")),
            "sese.023.001.11",
            "securities.csd.cash",
            SESE023_FIXTURE_XML,
        );
        let parsed = parse_message("sese.023", payload.as_bytes())
            .unwrap_or_else(|err| panic!("{label} fixture must parse: {err:?}"));

        let err = runtime
            .validate_profile_submission(profile, "sese.023", &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(
            matches!(err, MsgError::ValidationFailed),
            "{label} should fail closed, got {err:?}"
        );
        assert!(
            runtime.message_status("sese.023:DVP-FIXTURE-1").is_none(),
            "incomplete {label} mapping must not create a settlement record"
        );
    }
}

#[test]
fn securities_profile_rejects_sese023_ledger_crosswalk_value_mismatches() {
    let cases = [
        (
            "unknown delivery account",
            SESE023_FIXTURE_XML.replace("DLVRY-ACC", "UNKNOWN-ACC"),
            "DlvrgSttlmPties/Acct",
            InvalidValueKind::Enum,
        ),
        (
            "wrong party for account",
            SESE023_FIXTURE_XML.replace("DEUTDEFF", "MARKDEFF"),
            "DlvrgSttlmPties/Acct",
            InvalidValueKind::Enum,
        ),
    ];

    for (label, document, expected_field, expected_kind) in cases {
        let (mut config, _reference_files) = sample_config_with_live_reference_data();
        config.profiles.push(live_securities_lifecycle_profile());
        let runtime = configured_runtime(&config);
        let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");
        let payload = data_pdu_with_app_header(
            &format!("SEC-INSTR-MISMATCH-{}", label.replace(' ', "-")),
            "sese.023.001.11",
            "securities.csd.cash",
            &document,
        );
        let parsed = parse_message("sese.023", payload.as_bytes())
            .unwrap_or_else(|err| panic!("{label} fixture must parse: {err:?}"));
        let err = runtime
            .validate_profile_submission(profile, "sese.023", &parsed, payload.as_bytes())
            .unwrap_err();

        match err {
            MsgError::InvalidValue { field, kind } => {
                assert_eq!(field, expected_field, "{label} field");
                assert_eq!(kind, expected_kind, "{label} kind");
            }
            other => panic!("{label} produced unexpected error: {other:?}"),
        }
        assert!(
            runtime.message_status("sese.023:DVP-FIXTURE-1").is_none(),
            "mismatched {label} must not create a settlement record"
        );
    }

    let (mut config, _reference_files) = sample_config_with_live_reference_data();
    config.profiles.push(live_securities_lifecycle_profile());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");
    let payload = data_pdu_with_app_header(
        "SEC-INSTR-MISMATCH-CURRENCY",
        "sese.023.001.11",
        "securities.csd.cash",
        &SESE023_FIXTURE_XML.replace("Ccy=\"USD\"", "Ccy=\"EUR\""),
    );
    let parsed = parse_message("sese.023", payload.as_bytes()).expect_value();
    let err = runtime
        .validate_profile_submission(profile, "sese.023", &parsed, payload.as_bytes())
        .unwrap_err();
    match err {
        MsgError::InvalidIdentifier { field, kind } => {
            assert_eq!(field, "CashLeg/Ccy");
            assert_eq!(kind, IdentifierKind::Currency);
        }
        other => panic!("cash-leg mismatch produced unexpected error: {other:?}"),
    }
}

#[test]
fn checked_in_securities_fixtures_reject_profile_version_and_root_drift() {
    let (mut config, _reference_files) = sample_config_with_live_reference_data();
    config.profiles.push(live_securities_lifecycle_profile());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "securities-csd-lifecycle-fixtures");

    let wrong_version_payload = data_pdu_with_app_header(
        "SEC-INSTR-BAD-VERSION",
        "sese.023.999.99",
        "securities.csd.cash",
        &SESE023_FIXTURE_XML.replace("sese.023.001.11", "sese.023.999.99"),
    );
    let wrong_version = parse_message("sese.023", wrong_version_payload.as_bytes()).expect_value();
    let err = runtime
        .validate_profile_submission(
            profile,
            "sese.023",
            &wrong_version,
            wrong_version_payload.as_bytes(),
        )
        .expect_error();
    assert!(matches!(err, MsgError::UnknownMessageType));

    let root_drift_payload = data_pdu_with_app_header(
        "SEC-INSTR-ROOT-DRIFT",
        "sese.023.001.11",
        "securities.csd.cash",
        &SESE023_FIXTURE_XML.replace("SctiesSttlmTxInstr", "SctiesSttlmTxConf"),
    );
    let err = parse_message("sese.023", root_drift_payload.as_bytes()).expect_error();
    assert!(matches!(err, MsgError::UnknownMessageType));

    assert!(
        runtime.message_status("sese.023:DVP-FIXTURE-1").is_none(),
        "negative fixture drift must not create a securities settlement record"
    );
}

#[test]
fn checked_in_colr012_fixture_records_collateral_context() {
    let mut config = sample_config();
    config.profiles.push(live_collateral_lifecycle_profile());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "collateral-lifecycle-fixtures");
    let parsed = parse_message("colr.012", COLR012_FIXTURE_XML.as_bytes()).expect_value();
    let metadata = runtime
        .validate_profile_submission(profile, "colr.012", &parsed, COLR012_FIXTURE_XML.as_bytes())
        .expect_value();
    assert_eq!(metadata.profile_id(), Some("collateral-lifecycle-fixtures"));
    assert_eq!(metadata.message_type(), Some("colr.012"));
    assert_eq!(metadata.business_message_id(), None);

    let message_id =
        Iso20022BridgeRuntime::lifecycle_message_id("colr.012", &parsed).expect_value();
    assert_eq!(message_id, "colr.012:COLR-FIXTURE-1");
    assert!(runtime.check_and_record_inbound(&message_id, metadata));
    let outcome = runtime
        .apply_inbound_lifecycle_message(&message_id, "colr.012", &parsed)
        .expect_value();
    assert_eq!(outcome.action(), "recorded");
    assert_eq!(outcome.lifecycle_status_code(), Some("ACSC"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("MARGIN"));
    assert_eq!(outcome.referenced_message_id(), None);

    let status = runtime.message_status(&message_id).expect_value();
    assert_eq!(status.status_label(), "Accepted");
    assert_eq!(status.pacs002_code(), "ACSP");
    assert_eq!(status.collateral_obligation_id(), Some("REPO-123"));
    assert_eq!(status.collateral_original_amount(), Some("1000000"));
    assert_eq!(status.collateral_original_currency(), Some("USD"));
    assert_eq!(
        status.collateral_original_instrument_id(),
        Some("US0378331005")
    );
    assert_eq!(status.collateral_substitute_amount(), Some("1002000"));
    assert_eq!(status.collateral_substitute_currency(), Some("USD"));
    assert_eq!(
        status.collateral_substitute_instrument_id(),
        Some("US5949181045")
    );
    assert_eq!(status.collateral_effective_date(), Some("2024-04-05"));
    assert_eq!(status.collateral_substitution_type(), Some("PARTIAL"));
    assert_eq!(status.collateral_haircut(), Some("50"));
    assert_eq!(status.collateral_reason_code(), Some("MARGIN"));
}

#[test]
fn live_rail_profile_xsd_fixtures_accept_supported_messages() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let cases = vec![
        (
            "swift-cbpr-plus",
            "pacs.008",
            "swift.cbprplus.02",
            swift_live_pacs008_xml("SWIFT-XSD-1", "123e4567-e89b-12d3-a456-426614174100"),
        ),
        (
            "fedwire-funds",
            "pacs.008",
            "fedwire.funds.01",
            fedwire_pacs008_xml("FEDWIRE-XSD-1", "123e4567-e89b-12d3-a456-426614174101"),
        ),
        (
            "sepa-sct-inst",
            "pacs.008",
            "sepa.sct.inst",
            live_pacs008_xml(
                "SEPA-XSD-1",
                "pacs.008.001.08",
                "sepa.sct.inst",
                "EUR",
                "10.00",
                "123e4567-e89b-12d3-a456-426614174102",
            ),
        ),
        (
            "securities-csd",
            "pacs.009",
            "securities.csd.cash",
            live_pacs009_xml("SECURITIES-XSD-1", "pacs.009.001.08", "securities.csd.cash"),
        ),
    ];

    for (profile_id, message_type, expected_service, payload) in cases {
        let parsed = parse_message(message_type, payload.as_bytes())
            .unwrap_or_else(|err| panic!("{profile_id} fixture must parse: {err:?}"));
        let profile = runtime
            .resolve_profile(Some(profile_id))
            .unwrap_or_else(|| panic!("{profile_id} profile"));
        let metadata = runtime
            .validate_profile_submission(profile, message_type, &parsed, payload.as_bytes())
            .unwrap_or_else(|err| panic!("{profile_id} fixture must validate: {err:?}"));

        assert_eq!(metadata.profile_id(), Some(profile_id));
        assert_eq!(metadata.business_service(), Some(expected_service));
        assert_eq!(
            metadata.reference_snapshot_id(),
            Some(runtime.reference_data().snapshot_id().as_str())
        );
        assert_eq!(metadata.message_type(), Some(message_type));
    }
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_wrong_business_services() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let cases = vec![
        (
            "fedwire-funds",
            "pacs.008",
            swift_live_pacs008_xml("FEDWIRE-BAD-SVC", "123e4567-e89b-12d3-a456-426614174201"),
        ),
        (
            "sepa-sct-inst",
            "pacs.008",
            live_pacs008_xml(
                "SEPA-BAD-SVC",
                "pacs.008.001.08",
                "fedwire.funds.01",
                "EUR",
                "10.00",
                "123e4567-e89b-12d3-a456-426614174202",
            ),
        ),
        (
            "securities-csd",
            "pacs.009",
            live_pacs009_xml("SECURITIES-BAD-SVC", "pacs.009.001.08", "sepa.sct.inst"),
        ),
    ];

    for (profile_id, message_type, payload) in cases {
        let parsed = parse_message(message_type, payload.as_bytes())
            .unwrap_or_else(|err| panic!("{profile_id} wrong-service fixture parses: {err:?}"));
        let profile = runtime
            .resolve_profile(Some(profile_id))
            .unwrap_or_else(|| panic!("{profile_id} profile"));
        let err = runtime
            .validate_profile_submission(profile, message_type, &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(matches!(
            err,
            MsgError::InvalidValue {
                field,
                kind: InvalidValueKind::Enum
            } if field == "AppHdr/BizSvc"
        ));
    }
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_missing_required_app_header_members() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let base_payload =
        swift_live_pacs008_xml("SWIFT-MISSING-BAH", "123e4567-e89b-12d3-a456-426614174220");
    let profile = test_profile(&runtime, "swift-cbpr-plus");

    for tag in ["BizMsgIdr", "MsgDefIdr", "CreDt"] {
        let payload = remove_xml_element(&base_payload, tag);
        let parsed = parse_message("pacs.008", payload.as_bytes())
            .unwrap_or_else(|err| panic!("missing-{tag} fixture parses: {err:?}"));
        let err = runtime
            .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(
            matches!(err, MsgError::MissingField("AppHdr")),
            "missing {tag} returned {err:?}"
        );
    }
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_missing_required_business_service() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let cases = vec![
        (
            "fedwire-funds",
            "pacs.008",
            remove_xml_element(
                &fedwire_pacs008_xml(
                    "FEDWIRE-MISSING-SVC",
                    "123e4567-e89b-12d3-a456-426614174221",
                ),
                "BizSvc",
            ),
        ),
        (
            "sepa-sct-inst",
            "pacs.008",
            remove_xml_element(
                &live_pacs008_xml(
                    "SEPA-MISSING-SVC",
                    "pacs.008.001.08",
                    "sepa.sct.inst",
                    "EUR",
                    "10.00",
                    "123e4567-e89b-12d3-a456-426614174222",
                ),
                "BizSvc",
            ),
        ),
        (
            "securities-csd",
            "pacs.009",
            remove_xml_element(
                &live_pacs009_xml(
                    "SECURITIES-MISSING-SVC",
                    "pacs.009.001.08",
                    "securities.csd.cash",
                ),
                "BizSvc",
            ),
        ),
    ];

    for (profile_id, message_type, payload) in cases {
        let parsed = parse_message(message_type, payload.as_bytes())
            .unwrap_or_else(|err| panic!("{profile_id} missing-service fixture parses: {err:?}"));
        let profile = runtime
            .resolve_profile(Some(profile_id))
            .unwrap_or_else(|| panic!("{profile_id} profile"));
        let err = runtime
            .validate_profile_submission(profile, message_type, &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(
            matches!(err, MsgError::MissingField("AppHdr/BizSvc")),
            "{profile_id} returned {err:?}"
        );
    }
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_empty_required_business_service() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let payload = fedwire_pacs008_xml("FEDWIRE-EMPTY-SVC", "123e4567-e89b-12d3-a456-426614174223")
        .replace("<BizSvc>fedwire.funds.01</BizSvc>", "<BizSvc></BizSvc>");
    let profile = test_profile(&runtime, "fedwire-funds");
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(err, MsgError::MissingField("AppHdr/BizSvc")));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_unstructured_postal_address_lines() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let payload = swift_live_pacs008_xml(
        "SWIFT-UNSTRUCTURED-ADDRESS",
        "123e4567-e89b-12d3-a456-426614174230",
    )
    .replace(
        "<DbtrAcct>",
        "<Dbtr><PstlAdr><AdrLine>flat address line</AdrLine></PstlAdr></Dbtr>\n        <DbtrAcct>",
    );
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(
        err,
        MsgError::InvalidValue {
            field,
            kind: InvalidValueKind::Enum
        } if field == "PstlAdr/AdrLine"
    ));
}

#[test]
fn live_profile_rejects_exact_unstructured_postal_address_field() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let parsed = parse_message(
        "pacs.008",
        b"DataPDU/AppHdr/BizMsgIdr=SWIFT-UNSTRUCTURED-ADDRESS-FIELD\nDataPDU/AppHdr/MsgDefIdr=pacs.008.001.08\nDataPDU/AppHdr/CreDt=2025-01-01T12:00:00Z\nDataPDU/AppHdr/BizSvc=swift.cbprplus.02\nMsgId=m-profile\nUETR=123e4567-e89b-12d3-a456-426614174232\nIntrBkSttlmAmt=10.00\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=MARKDEFF\nPstlAdr/AdrLine=flat address line",
    )
    .expect_value();
    let profile = test_profile(&runtime, "swift-cbpr-plus");

    let err = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_error();

    assert!(matches!(
        err,
        MsgError::InvalidValue {
            field,
            kind: InvalidValueKind::Enum
        } if field == "PstlAdr/AdrLine"
    ));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_oversized_supplementary_data() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let oversized = "A".repeat(2100);
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-OVERSIZED-SUPPLEMENTARY",
        "123e4567-e89b-12d3-a456-426614174231",
    )
    .replace(
        "</CdtTrfTxInf>",
        &format!(
            "<SplmtryData><Envelope>{oversized}</Envelope></SplmtryData>\n      </CdtTrfTxInf>"
        ),
    );
    let profile = test_profile(&runtime, "fedwire-funds");
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(
        err,
        MsgError::TooManyOccurrences {
            field: "SplmtryData",
            max: 2048,
            actual
        } if actual > 2048
    ));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_version_and_amount_drift() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let bad_version = live_pacs008_xml(
        "FEDWIRE-BAD-VERSION",
        "pacs.008.999.99",
        "fedwire.funds.01",
        "USD",
        "10.00",
        "123e4567-e89b-12d3-a456-426614174301",
    );
    let fedwire = test_profile(&runtime, "fedwire-funds");
    let err = test_profile_payload_error(&runtime, fedwire, "pacs.008", &bad_version);
    assert!(matches!(err, MsgError::UnknownMessageType));

    let bad_minor_units = live_pacs008_xml(
        "SEPA-BAD-AMOUNT",
        "pacs.008.001.08",
        "sepa.sct.inst",
        "EUR",
        "10.001",
        "123e4567-e89b-12d3-a456-426614174302",
    );
    let sepa = test_profile(&runtime, "sepa-sct-inst");
    let err = test_profile_payload_error(&runtime, sepa, "pacs.008", &bad_minor_units);
    assert!(matches!(
        err,
        MsgError::InvalidValue {
            field,
            kind: InvalidValueKind::Amount
        } if field == "IntrBkSttlmAmt"
    ));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_header_document_definition_drift() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-BAH-DOCUMENT-DRIFT",
        "123e4567-e89b-12d3-a456-426614174303",
    )
    .replace(
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08",
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.10",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_spoofed_document_namespace() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-SPOOFED-DOCUMENT-NS",
        "123e4567-e89b-12d3-a456-426614174304",
    )
    .replace(
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08",
        "https://attacker.invalid/schema:pacs.008.001.08",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_unqualified_document_namespace() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-UNQUALIFIED-DOCUMENT-NS",
        "123e4567-e89b-12d3-a456-426614174305",
    )
    .replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
        "<Document>",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_mismatched_closing_tag() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-MISMATCHED-CLOSE",
        "123e4567-e89b-12d3-a456-426614174307",
    )
    .replace("</GrpHdr>", "</WrongGrpHdr>");

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_mixed_xml_content() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-MIXED-CONTENT",
        "123e4567-e89b-12d3-a456-426614174314",
    )
    .replace("<GrpHdr><MsgId>", "<GrpHdr>mixed<MsgId>");

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_unquoted_document_namespace_attribute() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-UNQUOTED-DOCUMENT-NS",
        "123e4567-e89b-12d3-a456-426614174308",
    )
    .replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
        r#"<Document xmlns=urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08>"#,
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_doctype_declaration() {
    let payload = format!(
        "{}{}",
        r#"<!DOCTYPE Document [<!ENTITY x "boom">]>"#,
        fedwire_pacs008_xml("FEDWIRE-DOCTYPE", "123e4567-e89b-12d3-a456-426614174309")
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_malformed_document_qname() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-MALFORMED-QNAME",
        "123e4567-e89b-12d3-a456-426614174310",
    )
    .replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
        r#"<pacs::Document xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
    )
    .replace("</Document>", "</pacs::Document>");

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_unknown_xml_entity_reference() {
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-&xxe;-ENTITY",
        "123e4567-e89b-12d3-a456-426614174311",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_unterminated_xml_entity_reference() {
    let payload = live_pacs008_xml(
        "FEDWIRE-UNTERMINATED-ENTITY",
        "pacs.008.001.08",
        "fedwire.funds.01",
        "US&amp",
        "10.00",
        "123e4567-e89b-12d3-a456-426614174312",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_reject_invalid_numeric_xml_character_reference() {
    let payload = live_pacs008_xml(
        "FEDWIRE-BAD-NUMERIC-ENTITY",
        "pacs.008.001.08",
        "fedwire.funds.01",
        "US&#x0;",
        "10.00",
        "123e4567-e89b-12d3-a456-426614174313",
    );

    let err = parse_message("pacs.008", payload.as_bytes()).expect_error();

    assert!(matches!(err, MsgError::InvalidFormat));
}

#[test]
fn live_rail_profile_xsd_fixtures_accept_prefixed_document_namespace() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "fedwire-funds");
    let payload = fedwire_pacs008_xml(
        "FEDWIRE-PREFIXED-DOCUMENT-NS",
        "123e4567-e89b-12d3-a456-426614174306",
    )
    .replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
        r#"<pacs:Document xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
    )
    .replace("<FIToFICstmrCdtTrf>", "<pacs:FIToFICstmrCdtTrf>")
    .replace("</FIToFICstmrCdtTrf>", "</pacs:FIToFICstmrCdtTrf>")
    .replace("</Document>", "</pacs:Document>");

    let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();

    runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_value();
}

#[test]
fn live_rail_profile_rejects_malformed_uetr_values() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    let cases = [
        "123e4567e89b12d3a456426614174000",
        "123e4567-e89b-12d3-a456-42661417400",
        "123e4567-e89b-12d3-a456-4266141740000",
        "123e4567_e89b_12d3_a456_426614174000",
        "123e4567-e89b-12d3-a456-42661417400g",
    ];

    for (idx, bad_uetr) in cases.into_iter().enumerate() {
        let payload = live_pacs008_xml(
            &format!("SWIFT-BAD-UETR-{idx}"),
            "pacs.008.001.08",
            "swift.cbprplus.02",
            "USD",
            "10.00",
            bad_uetr,
        );
        let parsed = parse_message("pacs.008", payload.as_bytes())
            .unwrap_or_else(|err| panic!("bad UETR fixture {idx} parses: {err:?}"));
        let err = runtime
            .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
            .unwrap_err();

        assert!(matches!(
            err,
            MsgError::InvalidValue {
                field,
                kind: InvalidValueKind::Enum
            } if field == "UETR"
        ));
    }
}

#[test]
fn live_rail_profile_rejects_missing_required_uetr() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    let payload =
        swift_live_pacs008_xml("SWIFT-MISSING-UETR", "123e4567-e89b-12d3-a456-426614174510")
            .replace(
                "<PmtId><UETR>123e4567-e89b-12d3-a456-426614174510</UETR></PmtId>",
                "<PmtId/>",
            );
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(err, MsgError::MissingField("UETR")));
}

#[test]
fn uetr_validator_rejects_malformed_and_padded_values() {
    assert!(is_valid_uetr("123e4567-e89b-12d3-a456-426614174000"));
    assert!(is_valid_uetr("123E4567-E89B-12D3-A456-426614174000"));
    for bad_uetr in [
        "123e4567e89b12d3a456426614174000",
        "123e4567-e89b-12d3-a456-42661417400",
        "123e4567-e89b-12d3-a456-4266141740000",
        "123e4567_e89b_12d3_a456_426614174000",
        "123e4567-e89b-12d3-a456-42661417400g",
        " 123e4567-e89b-12d3-a456-426614174000",
        "123e4567-e89b-12d3-a456-426614174000 ",
    ] {
        assert!(!is_valid_uetr(bad_uetr), "{bad_uetr} must be invalid");
    }
}

#[test]
fn unstructured_postal_address_detector_matches_exact_indexed_and_xml_paths() {
    for field in [
        "AdrLine",
        "AdrLine[0]",
        "PstlAdr/AdrLine",
        "Document/FIToFICstmrCdtTrf/CdtTrfTxInf/Dbtr/PstlAdr/AdrLine",
        "Document/FIToFICstmrCdtTrf/CdtTrfTxInf/Dbtr/PstlAdr/AdrLine[0]",
    ] {
        assert!(
            is_unstructured_postal_address_field(field),
            "expected {field} to be treated as an unstructured address"
        );
    }
    for field in [
        "PstlAdr/Ctry",
        "Document/FIToFICstmrCdtTrf/CdtTrfTxInf/Dbtr/PstlAdr/Ctry",
        "NotAdrLine",
    ] {
        assert!(
            !is_unstructured_postal_address_field(field),
            "expected {field} to remain allowed"
        );
    }
}

#[test]
fn live_profile_idempotency_rejects_validated_business_message_id_and_uetr_replays() {
    let (config, _reference_files) = sample_config_with_live_reference_data();
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "swift-cbpr-plus");

    let first_payload =
        swift_live_pacs008_xml("SWIFT-REPLAY-1", "123e4567-e89b-12d3-a456-426614174500");
    let first = parse_message("pacs.008", first_payload.as_bytes()).expect_value();
    let first_metadata = runtime
        .validate_profile_submission(profile, "pacs.008", &first, first_payload.as_bytes())
        .expect_value();
    assert!(runtime.check_and_record_inbound("rail-msg-1", first_metadata));

    let uetr_replay_payload =
        swift_live_pacs008_xml("SWIFT-REPLAY-2", "123E4567-E89B-12D3-A456-426614174500");
    let uetr_replay = parse_message("pacs.008", uetr_replay_payload.as_bytes()).expect_value();
    let uetr_replay_metadata = runtime
        .validate_profile_submission(
            profile,
            "pacs.008",
            &uetr_replay,
            uetr_replay_payload.as_bytes(),
        )
        .expect_value();
    assert!(!runtime.check_and_record_inbound("rail-msg-2", uetr_replay_metadata));

    let biz_replay_payload =
        swift_live_pacs008_xml("SWIFT-REPLAY-1", "123e4567-e89b-12d3-a456-426614174501");
    let biz_replay = parse_message("pacs.008", biz_replay_payload.as_bytes()).expect_value();
    let biz_replay_metadata = runtime
        .validate_profile_submission(
            profile,
            "pacs.008",
            &biz_replay,
            biz_replay_payload.as_bytes(),
        )
        .expect_value();
    assert!(!runtime.check_and_record_inbound("rail-msg-3", biz_replay_metadata));
    assert_eq!(
        runtime
            .uetr_index
            .get(&normalise_uetr("123e4567-e89b-12d3-a456-426614174500"))
            .map(|entry| entry.clone()),
        Some("rail-msg-1".to_owned())
    );
    assert_eq!(
        runtime
            .business_message_id_index
            .get("SWIFT-REPLAY-1")
            .map(|entry| entry.value().clone()),
        Some("rail-msg-1".to_owned())
    );
}

#[test]
fn live_profile_rejects_mismatched_message_version() {
    let snapshot = r#"{
        "version":"2024-05-01",
        "source":"GLEIF sample",
        "entries":[{"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}]
    }"#;
    let file = write_snapshot(snapshot);
    let mut config = sample_config();
    config.reference_data.bic_lei_path = Some(file.path().to_path_buf());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    let payload = swift_pacs008_xml("HDR-BAD-VERSION", "123e4567-e89b-12d3-a456-426614174000")
        .replace("pacs.008.001.08", "pacs.008.999.99");
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn live_profile_rejects_mismatched_business_service() {
    let snapshot = r#"{
        "version":"2024-05-01",
        "source":"GLEIF sample",
        "entries":[{"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}]
    }"#;
    let file = write_snapshot(snapshot);
    let mut config = sample_config();
    config.reference_data.bic_lei_path = Some(file.path().to_path_buf());
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    let payload = swift_pacs008_xml("HDR-BAD-SERVICE", "123e4567-e89b-12d3-a456-426614174000")
        .replace("swift.cbprplus.02", "fedwire.funds.01");
    let err = test_profile_payload_error(&runtime, profile, "pacs.008", &payload);

    assert!(matches!(
        err,
        MsgError::InvalidValue {
            field,
            kind: InvalidValueKind::Enum
        } if field == "AppHdr/BizSvc"
    ));
}

#[test]
fn profile_validation_rejects_amount_minor_unit_mismatch() {
    let runtime = sample_runtime();
    let parsed = parse_message(
        "pacs.008",
        b"MsgId=m-minor\nIntrBkSttlmAmt=10.001\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect_value();
    let err = runtime
        .validate_profile_submission(runtime.default_profile(), "pacs.008", &parsed, b"minor")
        .expect_error();
    assert!(matches!(
        err,
        MsgError::InvalidValue {
            field,
            kind: InvalidValueKind::Amount
        } if field == "IntrBkSttlmAmt"
    ));
}

#[test]
fn profile_idempotency_rejects_replayed_uetr() {
    let runtime = sample_runtime();
    let first = test_metadata(
        "pacs.008",
        Some("biz-1".to_owned()),
        Some("123e4567-e89b-12d3-a456-426614174000".to_owned()),
        "hash-1".to_owned(),
    );
    let replay = test_metadata(
        "pacs.008",
        Some("biz-2".to_owned()),
        Some("123E4567-E89B-12D3-A456-426614174000".to_owned()),
        "hash-2".to_owned(),
    );
    assert!(runtime.check_and_record_inbound("msg-1", first));
    assert!(!runtime.check_and_record_inbound("msg-2", replay));
}

#[test]
fn profile_idempotency_rejects_replayed_business_message_id() {
    let runtime = sample_runtime();
    let first = test_metadata(
        "pacs.008",
        Some(" biz-duplicate ".to_owned()),
        Some("123e4567-e89b-12d3-a456-426614174000".to_owned()),
        "hash-1".to_owned(),
    );
    let replay = test_metadata(
        "pacs.008",
        Some("biz-duplicate".to_owned()),
        Some("123e4567-e89b-12d3-a456-426614174001".to_owned()),
        "hash-2".to_owned(),
    );

    assert!(runtime.check_and_record_inbound("msg-1", first));
    assert!(!runtime.check_and_record_inbound("msg-2", replay));
    assert_eq!(
        runtime
            .business_message_id_index
            .get("biz-duplicate")
            .map(|entry| entry.value().clone()),
        Some("msg-1".to_owned())
    );
}

#[test]
fn retry_replacement_rejects_conflicting_uetr() {
    let runtime = sample_runtime();
    let first = test_metadata(
        "pacs.008",
        Some("biz-1".to_owned()),
        Some("123e4567-e89b-12d3-a456-426614174000".to_owned()),
        "hash-1".to_owned(),
    );
    let second = test_metadata(
        "pacs.008",
        Some("biz-2".to_owned()),
        Some("123e4567-e89b-12d3-a456-426614174001".to_owned()),
        "hash-2".to_owned(),
    );
    let conflicting_retry = test_metadata(
        "pacs.008",
        Some("biz-1-retry".to_owned()),
        Some("123E4567-E89B-12D3-A456-426614174001".to_owned()),
        "hash-3".to_owned(),
    );

    assert!(runtime.check_and_record_inbound("msg-1", first));
    assert!(runtime.check_and_record_inbound("msg-2", second));
    runtime.mark_rejected("msg-1", Some("retry allowed".to_owned()), Some("ED05"));

    assert!(!runtime.check_and_record_inbound("msg-1", conflicting_retry));
    assert_eq!(
        runtime
            .uetr_index
            .get(&normalise_uetr("123e4567-e89b-12d3-a456-426614174001"))
            .map(|entry| entry.clone()),
        Some("msg-2".to_owned())
    );
}

#[test]
fn retry_replacement_rejects_conflicting_business_message_id() {
    let runtime = sample_runtime();
    let first = test_metadata(
        "pacs.008",
        Some("biz-1".to_owned()),
        None,
        "hash-1".to_owned(),
    );
    let second = test_metadata(
        "pacs.008",
        Some("biz-2".to_owned()),
        None,
        "hash-2".to_owned(),
    );
    let conflicting_retry = test_metadata(
        "pacs.008",
        Some(" biz-2 ".to_owned()),
        None,
        "hash-3".to_owned(),
    );

    assert!(runtime.check_and_record_inbound("msg-1", first));
    assert!(runtime.check_and_record_inbound("msg-2", second));
    runtime.mark_rejected("msg-1", Some("retry allowed".to_owned()), Some("ED05"));

    assert!(!runtime.check_and_record_inbound("msg-1", conflicting_retry));
    assert_eq!(
        runtime
            .business_message_id_index
            .get(&normalise_business_message_id("biz-2").expect_value())
            .map(|entry| entry.clone()),
        Some("msg-2".to_owned())
    );
}

#[test]
fn durable_store_reloads_message_status() {
    let store = TempDir::new().expect_value();
    let config = durable_config(&store);
    {
        let runtime = configured_runtime(&config);
        record_test_business_message(&runtime, "persisted-msg", "persisted-biz", "persisted-hash");
        runtime.update_message_context(
            "persisted-msg",
            IsoMessageContext {
                settlement_amount: Some("99.50".to_owned()),
                settlement_currency: Some("USD".to_owned()),
                ..IsoMessageContext::default()
            },
        );
        runtime.mark_accepted("persisted-msg", "tx-persisted");
    }
    let reloaded = configured_runtime(&config);
    let status = reloaded.message_status("persisted-msg").expect_value();
    assert_eq!(status.status_label(), "Accepted");
    assert_eq!(status.transaction_hash(), Some("tx-persisted"));
    assert_eq!(status.settlement_amount(), Some("99.50"));
    assert_eq!(status.settlement_currency(), Some("USD"));
    assert!(!status.status_history().is_empty());
    let persisted_path = store
        .path()
        .join("messages")
        .join(message_filename("persisted-msg"));
    let persisted = fs::read_to_string(persisted_path).expect_value();
    let persisted_value = norito::json::from_json::<JsonValue>(&persisted).expect_value();
    assert!(persisted_record_from_value(&persisted_value).is_some());
    assert!(
        persisted_value
            .as_object()
            .and_then(|obj| obj.get(ISO_PERSISTED_RECORD_DIGEST_FIELD))
            .and_then(JsonValue::as_str)
            .is_some_and(|digest| digest.len() == 64)
    );
    let replay = test_metadata(
        "pacs.008",
        Some("persisted-biz".to_owned()),
        None,
        "replay-hash".to_owned(),
    );
    assert!(!reloaded.check_and_record_inbound("persisted-replay", replay));
}

fn read_audit_index(store: &TempDir) -> JsonValue {
    let index_path = store
        .path()
        .join(ISO_PERSISTED_AUDIT_DIR)
        .join(ISO_PERSISTED_AUDIT_INDEX_FILE);
    let index = fs::read_to_string(index_path).expect_value();
    norito::json::from_json::<JsonValue>(&index).expect_value()
}

#[track_caller]
fn assert_audit_record_count(store: &TempDir, expected: u64) {
    let index_value = read_audit_index(store);
    let index_obj = index_value.as_object().expect_value();
    assert!(persisted_audit_index_digest_matches(index_obj));
    assert_eq!(
        index_obj.get("record_count").and_then(JsonValue::as_u64),
        Some(expected)
    );
}

fn rewrite_persisted_record(path: &Path, mutate: impl FnOnce(&mut norito::json::Map)) {
    let text = fs::read_to_string(path).expect_value();
    let mut value = norito::json::from_json::<JsonValue>(&text).expect_value();
    {
        let obj = value.as_object_mut().expect_value();
        mutate(obj);
        obj.remove(ISO_PERSISTED_RECORD_DIGEST_FIELD);
        let digest = persisted_record_digest(&JsonValue::Object(obj.clone()));
        obj.insert(
            ISO_PERSISTED_RECORD_DIGEST_FIELD.to_owned(),
            JsonValue::from(digest.as_str()),
        );
        assert!(
            persisted_record_digest_matches(obj),
            "mutation must keep a valid persisted-record digest"
        );
    }
    fs::write(path, norito::json::to_string_pretty(&value).expect_value()).expect_value();
}

fn assert_digest_correct_record_mutation_is_rejected(
    message_id: &str,
    mutate: impl FnOnce(&mut norito::json::Map),
) {
    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        message_id,
        &format!("{message_id}-biz"),
        &format!("{message_id}-hash"),
        Some(&format!("tx-{message_id}")),
    );
    let path = store
        .path()
        .join("messages")
        .join(message_filename(message_id));
    rewrite_persisted_record(&path, mutate);

    let reloaded = configured_runtime(&config);
    assert!(
        reloaded.message_status(message_id).is_none(),
        "digest-correct malformed records must fail closed"
    );
    assert_audit_record_count(&store, 0);
}

fn read_external_audit_index(export: &TempDir) -> JsonValue {
    let index_path = export.path().join(ISO_PERSISTED_AUDIT_INDEX_FILE);
    let index = fs::read_to_string(index_path).expect_value();
    norito::json::from_json::<JsonValue>(&index).expect_value()
}

fn read_latest_audit_anchor(export: &TempDir) -> JsonValue {
    let anchor_path = export.path().join(ISO_AUDIT_EXPORT_LATEST_ANCHOR_FILE);
    let anchor = fs::read_to_string(anchor_path).expect_value();
    norito::json::from_json::<JsonValue>(&anchor).expect_value()
}

#[test]
fn durable_store_retention_is_independent_from_dedupe_ttl() {
    let store = TempDir::new().expect_value();
    let mut config = durable_config(&store);
    config.dedupe_ttl_secs = 0;
    let runtime = configured_runtime(&config);
    record_test_business_message(&runtime, "ttl-kept-a", "ttl-kept-a-biz", "ttl-kept-a-hash");
    runtime.mark_accepted("ttl-kept-a", "tx-ttl-kept-a");
    std::thread::sleep(Duration::from_millis(1));
    record_test_business_message(&runtime, "ttl-kept-b", "ttl-kept-b-biz", "ttl-kept-b-hash");

    assert!(runtime.message_status("ttl-kept-a").is_some());
    assert!(runtime.message_status("ttl-kept-b").is_some());
    let index_value = read_audit_index(&store);
    assert_eq!(
        index_value
            .as_object()
            .and_then(|obj| obj.get("record_count"))
            .and_then(JsonValue::as_u64),
        Some(2)
    );
}

#[test]
fn durable_store_compacts_oldest_record_when_max_records_exceeded() {
    let store = TempDir::new().expect_value();
    let mut config = durable_config(&store);
    config.store_max_records = 1;
    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "compact-old",
        "compact-old-biz",
        "compact-old-hash",
    );
    runtime.mark_accepted("compact-old", "tx-compact-old");
    std::thread::sleep(Duration::from_millis(1));
    record_test_business_message(
        &runtime,
        "compact-new",
        "compact-new-biz",
        "compact-new-hash",
    );

    assert!(runtime.message_status("compact-old").is_none());
    assert!(runtime.message_status("compact-new").is_some());
    assert!(
        runtime
            .business_message_id_index
            .get(&normalise_business_message_id("compact-old-biz").expect_value())
            .is_none()
    );
    assert!(
        !store
            .path()
            .join("messages")
            .join(message_filename("compact-old"))
            .exists()
    );
    let index_value = read_audit_index(&store);
    let index_obj = index_value.as_object().expect_value();
    assert!(persisted_audit_index_digest_matches(index_obj));
    assert_eq!(
        index_obj.get("record_count").and_then(JsonValue::as_u64),
        Some(1)
    );
    assert_eq!(
        index_obj
            .get("records")
            .and_then(JsonValue::as_array)
            .and_then(|entries| entries.first())
            .and_then(JsonValue::as_object)
            .and_then(|entry| entry.get("message_id"))
            .and_then(JsonValue::as_str),
        Some("compact-new")
    );
}

#[test]
fn durable_store_compacts_records_older_than_retention_window() {
    let store = TempDir::new().expect_value();
    let mut config = durable_config(&store);
    config.store_retention_secs = 1;
    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "age-expired",
        "age-expired-biz",
        "age-expired-hash",
    );
    runtime.mark_accepted("age-expired", "tx-age-expired");
    {
        let mut record = runtime.records.get_mut("age-expired").expect_value();
        record.updated_at = SystemTime::UNIX_EPOCH;
    }
    runtime.persist_message("age-expired");

    assert!(runtime.message_status("age-expired").is_none());
    assert!(
        !store
            .path()
            .join("messages")
            .join(message_filename("age-expired"))
            .exists()
    );
    assert_audit_record_count(&store, 0);
}

#[test]
fn durable_store_writes_tamper_evident_audit_index() {
    let store = TempDir::new().expect_value();
    let config = durable_config(&store);
    let runtime = configured_runtime(&config);
    for (message_id, business_id, payload_hash, tx_hash) in [
        ("audit-b", "audit-biz-b", "audit-hash-b", "tx-b"),
        ("audit-a", "audit-biz-a", "audit-hash-a", "tx-a"),
    ] {
        record_test_business_message(&runtime, message_id, business_id, payload_hash);
        runtime.mark_accepted(message_id, tx_hash);
    }

    let index_value = read_audit_index(&store);
    let index_obj = index_value.as_object().expect_value();
    assert_eq!(
        index_obj.get("version").and_then(JsonValue::as_u64),
        Some(ISO_PERSISTED_AUDIT_INDEX_VERSION)
    );
    assert_eq!(
        index_obj.get("record_count").and_then(JsonValue::as_u64),
        Some(2)
    );
    assert!(
        index_obj
            .get(ISO_PERSISTED_AUDIT_INDEX_DIGEST_FIELD)
            .and_then(JsonValue::as_str)
            .is_some_and(|digest| digest.len() == 64)
    );
    assert!(persisted_audit_index_digest_matches(index_obj));
    let entries = index_obj
        .get("records")
        .and_then(JsonValue::as_array)
        .expect_value();
    let message_ids = entries
        .iter()
        .map(|entry| {
            entry
                .as_object()
                .and_then(|obj| obj.get("message_id"))
                .and_then(JsonValue::as_str)
                .expect_value()
        })
        .collect::<Vec<_>>();
    assert_eq!(message_ids, vec!["audit-a", "audit-b"]);

    for entry in entries {
        let entry = entry.as_object().expect_value();
        let filename = entry
            .get("filename")
            .and_then(JsonValue::as_str)
            .expect_value();
        let entry_digest = entry
            .get(ISO_PERSISTED_RECORD_DIGEST_FIELD)
            .and_then(JsonValue::as_str)
            .expect_value();
        let record_path = store.path().join("messages").join(filename);
        let record = fs::read_to_string(record_path).expect_value();
        let record_value = norito::json::from_json::<JsonValue>(&record).expect_value();
        let record_obj = record_value.as_object().expect_value();
        assert!(persisted_record_digest_matches(record_obj));
        assert_eq!(
            record_obj
                .get(ISO_PERSISTED_RECORD_DIGEST_FIELD)
                .and_then(JsonValue::as_str),
            Some(entry_digest)
        );
    }

    let mut tampered_index = index_value.clone();
    tampered_index
        .as_object_mut()
        .expect_value()
        .insert("record_count".to_owned(), JsonValue::from(3_u64));
    assert!(!persisted_audit_index_digest_matches(
        tampered_index.as_object().expect_value()
    ));
}

#[test]
fn durable_store_exports_external_audit_notary_spool() {
    let store = TempDir::new().expect_value();
    let export = TempDir::new().expect_value();
    let mut config = durable_config(&store);
    config.audit_export_dir = Some(export.path().to_path_buf());
    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "external-audit-msg",
        "external-audit-biz",
        "external-audit-hash",
    );
    runtime.mark_accepted("external-audit-msg", "tx-external-audit");

    let local = read_audit_index(&store);
    let external = read_external_audit_index(&export);
    assert_eq!(external, local);
    let index_digest = audit_index_digest(&external).expect_value();
    let anchor = read_latest_audit_anchor(&export);
    let anchor_obj = anchor.as_object().expect_value();
    assert!(audit_export_anchor_digest_matches(anchor_obj));
    assert_eq!(
        anchor_obj.get("index_sha256").and_then(JsonValue::as_str),
        Some(index_digest)
    );
    assert_eq!(
        anchor_obj.get("record_count").and_then(JsonValue::as_u64),
        Some(1)
    );
    assert_eq!(
        anchor_obj.get("audit_index").and_then(JsonValue::as_object),
        external.as_object()
    );
    assert!(
        export
            .path()
            .join(ISO_AUDIT_EXPORT_ANCHOR_DIR)
            .join(format!("{index_digest}.notary.json"))
            .exists(),
        "digest-addressed notary preimage missing"
    );

    let mut tampered = anchor.clone();
    tampered
        .as_object_mut()
        .expect_value()
        .insert("record_count".to_owned(), JsonValue::from(2_u64));
    assert!(!audit_export_anchor_digest_matches(
        tampered.as_object().expect_value()
    ));
}

#[test]
fn durable_store_exports_audit_index_matching_persisted_manifest() {
    let store = TempDir::new().expect_value();
    let config = durable_config(&store);
    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "audit-export",
        "audit-export-biz",
        "audit-export-hash",
    );
    runtime.mark_accepted("audit-export", "tx-export");

    let exported = runtime.audit_index();
    let persisted = read_audit_index(&store);
    assert_eq!(exported, persisted);
    let exported_obj = exported.as_object().expect_value();
    assert!(persisted_audit_index_digest_matches(exported_obj));

    let mut tampered = exported.clone();
    tampered
        .as_object_mut()
        .expect_value()
        .insert("record_count".to_owned(), JsonValue::from(2_u64));
    assert!(!persisted_audit_index_digest_matches(
        tampered.as_object().expect_value()
    ));
}

#[test]
fn durable_store_audit_index_excludes_tampered_record_on_reload() {
    let store = TempDir::new().expect_value();
    let config = durable_config(&store);
    {
        let runtime = configured_runtime(&config);
        for (message_id, business_id, payload_hash, tx_hash) in [
            (
                "audit-clean",
                "audit-clean-biz",
                "audit-clean-hash",
                "tx-clean",
            ),
            (
                "audit-tampered",
                "audit-tampered-biz",
                "audit-tampered-hash",
                "tx-tampered",
            ),
        ] {
            record_test_business_message(&runtime, message_id, business_id, payload_hash);
            runtime.mark_accepted(message_id, tx_hash);
        }
    }
    let tampered_path = store
        .path()
        .join("messages")
        .join(message_filename("audit-tampered"));
    let original = fs::read_to_string(&tampered_path).expect_value();
    assert!(original.contains("tx-tampered"));
    fs::write(&tampered_path, original.replace("tx-tampered", "tx-forged")).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(reloaded.message_status("audit-clean").is_some());
    assert!(reloaded.message_status("audit-tampered").is_none());

    let index_value = read_audit_index(&store);
    let index_obj = index_value.as_object().expect_value();
    assert!(persisted_audit_index_digest_matches(index_obj));
    assert_eq!(
        index_obj.get("record_count").and_then(JsonValue::as_u64),
        Some(1)
    );
    let entries = index_obj
        .get("records")
        .and_then(JsonValue::as_array)
        .expect_value();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]
            .as_object()
            .and_then(|obj| obj.get("message_id"))
            .and_then(JsonValue::as_str),
        Some("audit-clean")
    );
    record_test_business_message(
        &reloaded,
        "audit-replacement",
        "audit-tampered-biz",
        "audit-replacement-hash",
    );
}

#[test]
fn durable_store_rejects_tampered_record_body() {
    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        "tamper-msg",
        "tamper-biz",
        "tamper-hash",
        Some("tx-original"),
    );
    let path = store
        .path()
        .join("messages")
        .join(message_filename("tamper-msg"));
    let original = fs::read_to_string(&path).expect_value();
    assert!(original.contains("tx-original"));
    fs::write(&path, original.replace("tx-original", "tx-forged")).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(
        reloaded.message_status("tamper-msg").is_none(),
        "tampered persisted records must not rebuild durable status"
    );
    assert_audit_record_count(&store, 0);
    record_test_business_message(&reloaded, "fresh-msg", "tamper-biz", "fresh-hash");
}

#[test]
fn durable_store_rejects_missing_record_digest() {
    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        "missing-digest-msg",
        "missing-digest-biz",
        "missing-digest-hash",
        None,
    );
    let path = store
        .path()
        .join("messages")
        .join(message_filename("missing-digest-msg"));
    let text = fs::read_to_string(&path).expect_value();
    let mut value = norito::json::from_json::<JsonValue>(&text).expect_value();
    let obj = value.as_object_mut().expect_value();
    assert!(obj.remove(ISO_PERSISTED_RECORD_DIGEST_FIELD).is_some());
    fs::write(&path, norito::json::to_string_pretty(&value).expect_value()).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(
        reloaded.message_status("missing-digest-msg").is_none(),
        "legacy or stripped records without a digest must fail closed"
    );
}

#[test]
fn durable_store_rejects_malformed_record_digest() {
    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        "bad-digest-msg",
        "bad-digest-biz",
        "bad-digest-hash",
        None,
    );
    let path = store
        .path()
        .join("messages")
        .join(message_filename("bad-digest-msg"));
    let text = fs::read_to_string(&path).expect_value();
    let mut value = norito::json::from_json::<JsonValue>(&text).expect_value();
    let obj = value.as_object_mut().expect_value();
    obj.insert(
        ISO_PERSISTED_RECORD_DIGEST_FIELD.to_owned(),
        JsonValue::from("not-a-canonical-sha256"),
    );
    fs::write(&path, norito::json::to_string_pretty(&value).expect_value()).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(
        reloaded.message_status("bad-digest-msg").is_none(),
        "malformed record digests must not be accepted"
    );
}

#[test]
fn durable_store_rejects_digest_correct_malformed_record_schema() {
    assert_digest_correct_record_mutation_is_rejected("missing-detail", |obj| {
        assert!(obj.remove("detail").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("missing-updated-at", |obj| {
        assert!(obj.remove("updated_at_ms").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("missing-ledger-queue-flag", |obj| {
        assert!(obj.remove("ledger_tx_queued").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("extra-root-field", |obj| {
        obj.insert("unexpected".to_owned(), JsonValue::from("drift"));
    });
    assert_digest_correct_record_mutation_is_rejected("missing-context-ledger", |obj| {
        let context = obj
            .get_mut("context")
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        assert!(context.remove("ledger_id").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("missing-metadata-service", |obj| {
        let metadata = obj
            .get_mut("metadata")
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        assert!(metadata.remove("business_service").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("extra-metadata-field", |obj| {
        let metadata = obj
            .get_mut("metadata")
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        metadata.insert("unexpected".to_owned(), JsonValue::from("drift"));
    });
    assert_digest_correct_record_mutation_is_rejected("missing-history-reason", |obj| {
        let history = obj
            .get_mut("status_history")
            .and_then(JsonValue::as_array_mut)
            .expect_value()
            .first_mut()
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        assert!(history.remove("reason_code").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("missing-history-updated-at", |obj| {
        let history = obj
            .get_mut("status_history")
            .and_then(JsonValue::as_array_mut)
            .expect_value()
            .first_mut()
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        assert!(history.remove("updated_at_ms").is_some());
    });
    assert_digest_correct_record_mutation_is_rejected("empty-status-history", |obj| {
        obj.insert("status_history".to_owned(), JsonValue::Array(Vec::new()));
    });
    assert_digest_correct_record_mutation_is_rejected("non-string-change-reason", |obj| {
        obj.insert(
            "change_reason_codes".to_owned(),
            JsonValue::Array(vec![JsonValue::from("RJCT"), JsonValue::from(7_u64)]),
        );
    });
    assert_digest_correct_record_mutation_is_rejected("control-detail", |obj| {
        obj.insert("detail".to_owned(), JsonValue::from("bad\nvalue"));
    });
    assert_digest_correct_record_mutation_is_rejected("padded-transaction-hash", |obj| {
        obj.insert("transaction_hash".to_owned(), JsonValue::from(" tx-drift"));
    });
    assert_digest_correct_record_mutation_is_rejected("padded-change-reason", |obj| {
        obj.insert(
            "change_reason_codes".to_owned(),
            JsonValue::Array(vec![JsonValue::from(" RJCT")]),
        );
    });
    assert_digest_correct_record_mutation_is_rejected("control-context-ledger", |obj| {
        let context = obj
            .get_mut("context")
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        context.insert("ledger_id".to_owned(), JsonValue::from("ledger\nid"));
    });
    assert_digest_correct_record_mutation_is_rejected("padded-metadata-service", |obj| {
        let metadata = obj
            .get_mut("metadata")
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        metadata.insert("business_service".to_owned(), JsonValue::from(" service"));
    });
    assert_digest_correct_record_mutation_is_rejected("control-history-detail", |obj| {
        let history = obj
            .get_mut("status_history")
            .and_then(JsonValue::as_array_mut)
            .expect_value()
            .first_mut()
            .and_then(JsonValue::as_object_mut)
            .expect_value();
        history.insert("detail".to_owned(), JsonValue::from("bad\nhistory"));
    });
}

#[test]
fn durable_store_rejects_digest_correct_message_id_filename_drift() {
    assert_digest_correct_record_mutation_is_rejected("embedded-message-id-drift", |obj| {
        obj.insert(
            "message_id".to_owned(),
            JsonValue::from("forged-embedded-message-id"),
        );
    });

    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        "filename-drift",
        "filename-drift-biz",
        "filename-drift-hash",
        Some("tx-filename-drift"),
    );
    let messages_dir = store.path().join("messages");
    let expected_path = messages_dir.join(message_filename("filename-drift"));
    let drifted_path = messages_dir.join(message_filename("filename-drift-forged"));
    fs::rename(&expected_path, &drifted_path).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(reloaded.message_status("filename-drift").is_none());
    assert!(reloaded.message_status("filename-drift-forged").is_none());
    assert_audit_record_count(&store, 0);
}

#[cfg(unix)]
#[test]
fn durable_store_rejects_symlinked_record_on_reload() {
    let store = TempDir::new().expect_value();
    let config = persist_test_inbound(
        &store,
        "symlinked-record",
        "symlinked-record-biz",
        "symlinked-record-hash",
        Some("tx-symlinked-record"),
    );
    let messages_dir = store.path().join("messages");
    let expected_path = messages_dir.join(message_filename("symlinked-record"));
    let target_path = store.path().join("symlink-target.json");
    fs::rename(&expected_path, &target_path).expect_value();
    std::os::unix::fs::symlink(&target_path, &expected_path).expect_value();

    let reloaded = configured_runtime(&config);
    assert!(reloaded.message_status("symlinked-record").is_none());
    assert_audit_record_count(&store, 0);
}

#[cfg(unix)]
#[test]
fn durable_store_rejects_symlinked_messages_dir_on_reload() {
    let target = TempDir::new().expect_value();
    persist_test_inbound(
        &target,
        "symlinked-messages-dir",
        "symlinked-messages-dir-biz",
        "symlinked-messages-dir-hash",
        Some("tx-symlinked-messages-dir"),
    );

    let store = TempDir::new().expect_value();
    std::os::unix::fs::symlink(
        target.path().join("messages"),
        store.path().join("messages"),
    )
    .expect_value();
    let config = durable_config(&store);

    let reloaded = configured_runtime(&config);
    assert!(reloaded.message_status("symlinked-messages-dir").is_none());
    assert_audit_record_count(&store, 0);
}

#[cfg(unix)]
#[test]
fn durable_store_refuses_symlinked_messages_dir_on_persist() {
    let store = TempDir::new().expect_value();
    let target = TempDir::new().expect_value();
    std::os::unix::fs::symlink(target.path(), store.path().join("messages")).expect_value();
    let config = durable_config(&store);

    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "symlinked-persist-dir",
        "symlinked-persist-dir-biz",
        "symlinked-persist-dir-hash",
    );

    assert!(runtime.message_status("symlinked-persist-dir").is_some());
    assert!(
        !target
            .path()
            .join(message_filename("symlinked-persist-dir"))
            .exists(),
        "persist_message must not follow a symlinked messages directory"
    );
    assert_audit_record_count(&store, 0);
}

#[cfg(unix)]
#[test]
fn durable_store_refuses_symlinked_audit_dir_on_persist() {
    let store = TempDir::new().expect_value();
    let target = TempDir::new().expect_value();
    std::os::unix::fs::symlink(target.path(), store.path().join(ISO_PERSISTED_AUDIT_DIR))
        .expect_value();
    let config = durable_config(&store);

    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "symlinked-audit-dir",
        "symlinked-audit-dir-biz",
        "symlinked-audit-dir-hash",
    );

    assert!(
        store
            .path()
            .join("messages")
            .join(message_filename("symlinked-audit-dir"))
            .exists(),
        "record persistence should still use the real messages directory"
    );
    assert!(
        !target.path().join(ISO_PERSISTED_AUDIT_INDEX_FILE).exists(),
        "persist_audit_index must not follow a symlinked audit directory"
    );
}

#[cfg(unix)]
#[test]
fn durable_store_refuses_symlinked_external_export_dirs() {
    let store = TempDir::new().expect_value();
    let export_parent = TempDir::new().expect_value();
    let export_target = TempDir::new().expect_value();
    let export_link = export_parent.path().join("export-link");
    std::os::unix::fs::symlink(export_target.path(), &export_link).expect_value();
    let mut config = durable_config(&store);
    config.audit_export_dir = Some(export_link);

    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "symlinked-export-root",
        "symlinked-export-root-biz",
        "symlinked-export-root-hash",
    );

    assert!(
        !export_target
            .path()
            .join(ISO_PERSISTED_AUDIT_INDEX_FILE)
            .exists(),
        "external export must not follow a symlinked export root"
    );
    assert!(
        !export_target
            .path()
            .join(ISO_AUDIT_EXPORT_LATEST_ANCHOR_FILE)
            .exists(),
        "external export must not write latest anchor through a symlinked root"
    );

    let export = TempDir::new().expect_value();
    let anchor_target = TempDir::new().expect_value();
    std::os::unix::fs::symlink(
        anchor_target.path(),
        export.path().join(ISO_AUDIT_EXPORT_ANCHOR_DIR),
    )
    .expect_value();
    let mut anchor_config = sample_config();
    anchor_config.store_dir = Some(store.path().to_path_buf());
    anchor_config.audit_export_dir = Some(export.path().to_path_buf());
    let anchor_runtime = Iso20022BridgeRuntime::from_config(&anchor_config)
        .expect_value()
        .expect_value();
    record_test_business_message(
        &anchor_runtime,
        "symlinked-anchor-dir",
        "symlinked-anchor-dir-biz",
        "symlinked-anchor-dir-hash",
    );
    let external = read_external_audit_index(&export);
    let index_digest = audit_index_digest(&external).expect_value();
    assert!(
        export
            .path()
            .join(ISO_AUDIT_EXPORT_LATEST_ANCHOR_FILE)
            .exists(),
        "latest anchor should still be written to the real export root"
    );
    assert!(
        !anchor_target
            .path()
            .join(format!("{index_digest}.notary.json"))
            .exists(),
        "digest-addressed anchors must not follow a symlinked anchors directory"
    );
}

#[test]
fn durable_store_rejects_oversized_record_on_reload() {
    assert_digest_correct_record_mutation_is_rejected("oversized-record", |obj| {
        let oversized_detail =
            "x".repeat(usize::try_from(ISO_PERSISTED_RECORD_MAX_BYTES).expect_value() + 1);
        obj.insert(
            "detail".to_owned(),
            JsonValue::from(oversized_detail.as_str()),
        );
    });
}

#[test]
fn durable_store_removes_oversized_record_on_persist() {
    let store = TempDir::new().expect_value();
    let config = durable_config(&store);
    let runtime = configured_runtime(&config);
    record_test_business_message(
        &runtime,
        "oversized-persist",
        "oversized-persist-biz",
        "oversized-persist-hash",
    );
    let path = store
        .path()
        .join("messages")
        .join(message_filename("oversized-persist"));
    assert!(path.exists(), "initial persisted record missing");

    let oversized_detail =
        "x".repeat(usize::try_from(ISO_PERSISTED_RECORD_MAX_BYTES).expect_value() + 1);
    runtime.mark_lifecycle_accepted("oversized-persist", Some(oversized_detail));

    assert!(
        !path.exists(),
        "oversized persisted records must remove stale on-disk state"
    );
    assert!(runtime.message_status("oversized-persist").is_some());
    assert_audit_record_count(&store, 0);

    let reloaded = configured_runtime(&config);
    assert!(reloaded.message_status("oversized-persist").is_none());
}

#[test]
fn runtime_rejects_invalid_alias_iban() {
    let mut config = sample_config();
    config.account_aliases[0].iban = "INVALID".to_string();
    let err = Iso20022BridgeRuntime::from_config(&config)
        .err()
        .expect_value();
    assert!(
        err.to_string()
            .contains("iso_bridge account alias `INVALID` is not a valid IBAN")
    );
}

#[test]
fn runtime_rejects_invalid_currency_code() {
    let mut config = sample_config();
    config.currency_assets[0].currency = "ZZZ".to_string();
    let err = Iso20022BridgeRuntime::from_config(&config)
        .err()
        .expect_value();
    assert!(
        err.to_string()
            .contains("iso_bridge currency binding `ZZZ` is not a valid ISO 4217 code")
    );
}

#[test]
fn runtime_rejects_zero_or_duplicate_currency_caps() {
    let mut zero = sample_config();
    zero.currency_assets[0].max_amount = Quantity::zero();
    let err = Iso20022BridgeRuntime::from_config(&zero)
        .err()
        .expect_value();
    assert!(
        err.to_string()
            .contains("max_amount must be greater than zero")
    );

    let mut duplicate = sample_config();
    duplicate
        .currency_assets
        .push(duplicate.currency_assets[0].clone());
    let err = Iso20022BridgeRuntime::from_config(&duplicate)
        .err()
        .expect_value();
    assert!(err.to_string().contains("duplicate currency binding `USD`"));
}

#[test]
fn runtime_accepts_asset_alias_currency_binding() {
    let mut config = sample_config();
    config.currency_assets[0].asset_definition = "usd#test".to_string();
    let runtime = configured_runtime(&config);
    let world = sample_world(Some("usd#test"));
    let world_view = world.view();

    let resolved = runtime
        .resolve_asset(&world_view, 10_000, "USD")
        .expect_value();

    assert_eq!(resolved.to_string(), sample_asset_definition_literal());
}

#[test]
fn runtime_rejects_legacy_signer_account_literal() {
    let mut config = sample_config();
    if let Some(ref mut signer) = config.signer {
        signer.account_id = LEGACY_PUBLIC_KEY_LITERAL.to_string();
    }
    let err = Iso20022BridgeRuntime::from_config(&config)
        .err()
        .expect_value();
    assert!(err.to_string().contains("signer account_id"));
}

#[test]
fn runtime_rejects_legacy_alias_account_literal() {
    let mut config = sample_config();
    config.account_aliases[0].account_id = LEGACY_PUBLIC_KEY_LITERAL.to_string();
    let err = Iso20022BridgeRuntime::from_config(&config)
        .err()
        .expect_value();
    assert!(err.to_string().contains("account alias"));
}

#[test]
fn dedupe_prevents_duplicates_within_ttl() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("abc"));
    assert!(!runtime.check_and_record_message("abc"));
}

#[test]
fn build_transaction_extracts_transfer() {
    let runtime = sample_runtime();
    let msg = parse_message(
        "pacs.008",
        b"MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF\nSplmtryData/SourceAccountAddress=0xdebtor\nSplmtryData/TargetAccountAddress=0xcreditor",
    )
    .expect_value();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let (payload, context) = runtime
        .build_pacs008_payload(&msg, &world_view, 10_000, &chain_id, &telemetry)
        .expect_value();
    assert_eq!(context.ledger_id.as_deref(), Some(chain_id.as_str()));
    let (_expected_account, canonical_account, _) = sample_account_bundle();
    assert_eq!(
        context.source_account_id.as_deref(),
        Some(canonical_account.as_str())
    );
    assert_eq!(
        context.target_account_id.as_deref(),
        Some(canonical_account.as_str())
    );
    let asset_definition = sample_asset_definition_literal();
    assert_eq!(
        context.asset_definition_id.as_deref(),
        Some(asset_definition.as_str())
    );
    assert_eq!(context.source_account_address.as_deref(), Some("0xdebtor"));
    assert_eq!(
        context.target_account_address.as_deref(),
        Some("0xcreditor")
    );
    assert!(context.asset_id.as_ref().is_some());

    assert_eq!(&payload.chain, &chain_id);
    runtime
        .sign_transaction_payload(payload.clone())
        .expect_value()
        .verify_signature()
        .expect_value();
    let metadata = &payload.metadata;

    let ledger_key = Name::from_str("iso20022_ledger_id").unwrap();
    let stored_ledger = metadata
        .get(&ledger_key)
        .and_then(|json| json.try_into_any_norito::<String>().ok())
        .expect_value();
    assert_eq!(stored_ledger, chain_id.as_str());

    let source_key = Name::from_str("iso20022_source_account_id").unwrap();
    let stored_source = metadata
        .get(&source_key)
        .and_then(|json| json.try_into_any_norito::<String>().ok())
        .expect_value();
    assert_eq!(stored_source, canonical_account);

    let asset_key = Name::from_str("iso20022_asset_definition_id").unwrap();
    let stored_asset = metadata
        .get(&asset_key)
        .and_then(|json| json.try_into_any_norito::<String>().ok())
        .expect_value();
    assert_eq!(stored_asset, asset_definition);

    let asset_id_key = Name::from_str("iso20022_asset_id").unwrap();
    let stored_asset_id = metadata
        .get(&asset_id_key)
        .and_then(|json| json.try_into_any_norito::<String>().ok())
        .expect_value();
    assert_eq!(context.asset_id.as_deref(), Some(stored_asset_id.as_str()));
}

#[test]
fn build_transaction_accepts_asset_alias_hint() {
    let runtime = sample_runtime();
    let msg = parse_message(
        "pacs.008",
        b"MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF\nSplmtryData/AssetDefinitionId=usd#test",
    )
    .expect_value();
    let world = sample_world(Some("usd#test"));
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let (_tx, context) = runtime
        .build_pacs008_payload(&msg, &world_view, 10_000, &chain_id, &telemetry)
        .expect_value();
    let expected_asset_definition = sample_asset_definition_literal();

    assert_eq!(
        context.asset_definition_id.as_deref(),
        Some(expected_asset_definition.as_str())
    );
}

enum PaymentTestRail {
    Pacs008,
    Pacs009,
}

fn assert_payment_supplementary_accounts_match(rail: &PaymentTestRail) {
    let runtime = sample_runtime();
    let mismatched_account =
        AccountId::new(fixture_key_pair(0xAB).public_key().clone()).to_string();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();

    for hint_field in ["SplmtryData/SourceAccountId", "SplmtryData/TargetAccountId"] {
        let (message_type, message) = match rail {
            PaymentTestRail::Pacs008 => (
                "pacs.008",
                format!(
                    "MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF\n{hint_field}={mismatched_account}"
                ),
            ),
            PaymentTestRail::Pacs009 => (
                "pacs.009",
                format!(
                    "BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=SECU\n{hint_field}={mismatched_account}"
                ),
            ),
        };
        let parsed = parse_message(message_type, message.as_bytes()).expect_value();
        let err = match rail {
            PaymentTestRail::Pacs008 => {
                runtime.build_pacs008_payload(&parsed, &world_view, 10_000, &chain_id, &telemetry)
            }
            PaymentTestRail::Pacs009 => {
                runtime.build_pacs009_payload(&parsed, &world_view, 10_000, &chain_id, &telemetry)
            }
        }
        .expect_error();
        assert!(matches!(
            err,
            MsgError::InvalidValue {
                field,
                kind: InvalidValueKind::Enum,
            } if field == hint_field
        ));
    }
}

fn assert_payment_currency_cap_and_asset_binding(rail: &PaymentTestRail) {
    let mut config = sample_config();
    config.currency_assets[0].max_amount = Quantity::from(100_u32);
    let runtime = configured_runtime(&config);
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let message = |amount: &str, extra: &str| {
        let (message_type, body) = match rail {
            PaymentTestRail::Pacs008 => (
                "pacs.008",
                format!(
                    "MsgId=m1\nIntrBkSttlmAmt={amount}\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF\n{extra}"
                ),
            ),
            PaymentTestRail::Pacs009 => (
                "pacs.009",
                format!(
                    "BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt={amount}\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=SECU\n{extra}"
                ),
            ),
        };
        parse_message(message_type, body.as_bytes()).expect_value()
    };
    let build = |message: &ParsedMessage| match rail {
        PaymentTestRail::Pacs008 => {
            runtime.build_pacs008_payload(message, &world_view, 10_000, &chain_id, &telemetry)
        }
        PaymentTestRail::Pacs009 => {
            runtime.build_pacs009_payload(message, &world_view, 10_000, &chain_id, &telemetry)
        }
    };

    build(&message("100", "")).expect_value();
    let err = build(&message("100.01", "")).expect_error();
    assert!(matches!(
        err,
        MsgError::InvalidValue {
            ref field,
            kind: InvalidValueKind::Amount,
        } if field == "IntrBkSttlmAmt"
    ));

    let other_asset = AssetDefinitionId::new(
        DomainId::try_new("test", "universal").expect_value(),
        "eur".parse().expect_value(),
    );
    let err = build(&message(
        "10",
        &format!("SplmtryData/AssetDefinitionId={other_asset}"),
    ))
    .expect_error();
    assert!(matches!(
        err,
        MsgError::InvalidValue {
            ref field,
            kind: InvalidValueKind::Enum,
        } if field == "SplmtryData/AssetDefinitionId"
    ));
}

enum PaymentIdentifierFailure {
    UnmappedIban,
    UnboundCurrency,
    UnknownBic,
}

fn assert_payment_identifier_rejected(rail: &PaymentTestRail, failure: &PaymentIdentifierFailure) {
    let snapshot = if matches!(failure, PaymentIdentifierFailure::UnknownBic) {
        Some(write_snapshot(
            r#"{
        "version":"2024-05-01",
        "source":"GLEIF sample",
        "entries":[
            {"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}
        ]
    }"#,
        ))
    } else {
        None
    };
    let mut config = sample_config();
    if let Some(file) = &snapshot {
        config.reference_data.bic_lei_path = Some(file.path().to_path_buf());
    }
    let runtime = configured_runtime(&config);
    let (message_type, message, expected_field, expected_kind) = match (rail, failure) {
        (PaymentTestRail::Pacs008, PaymentIdentifierFailure::UnmappedIban) => (
            "pacs.008",
            b"MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB29NWBK60161331926819\nCdtrAcct=GB29NWBK60161331926819\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF".as_slice(),
            "DbtrAcct",
            IdentifierKind::Iban,
        ),
        (PaymentTestRail::Pacs008, PaymentIdentifierFailure::UnboundCurrency) => (
            "pacs.008",
            b"MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=EUR\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF".as_slice(),
            "IntrBkSttlmCcy",
            IdentifierKind::Currency,
        ),
        (PaymentTestRail::Pacs008, PaymentIdentifierFailure::UnknownBic) => (
            "pacs.008",
            b"MsgId=m1\nIntrBkSttlmAmt=10\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=TESTUS33\nCdtrAgt=TESTUS33".as_slice(),
            "DbtrAgt",
            IdentifierKind::Bic,
        ),
        (PaymentTestRail::Pacs009, PaymentIdentifierFailure::UnmappedIban) => (
            "pacs.009",
            b"BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB29NWBK60161331926819\nCdtrAcct=GB29NWBK60161331926819\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=SECU".as_slice(),
            "DbtrAcct",
            IdentifierKind::Iban,
        ),
        (PaymentTestRail::Pacs009, PaymentIdentifierFailure::UnboundCurrency) => (
            "pacs.009",
            b"BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=EUR\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=SECU".as_slice(),
            "IntrBkSttlmCcy",
            IdentifierKind::Currency,
        ),
        (PaymentTestRail::Pacs009, PaymentIdentifierFailure::UnknownBic) => (
            "pacs.009",
            b"BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=TESTUS33\nInstdAgt=TESTUS33\nPurp=SECU".as_slice(),
            "InstgAgt",
            IdentifierKind::Bic,
        ),
    };
    let parsed = parse_message(message_type, message).expect_value();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let err = match rail {
        PaymentTestRail::Pacs008 => {
            runtime.build_pacs008_payload(&parsed, &world_view, 10_000, &chain_id, &telemetry)
        }
        PaymentTestRail::Pacs009 => {
            runtime.build_pacs009_payload(&parsed, &world_view, 10_000, &chain_id, &telemetry)
        }
    }
    .expect_error();
    match err {
        MsgError::InvalidIdentifier { ref field, kind } => {
            assert_eq!(field, expected_field);
            assert_eq!(kind, expected_kind);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn pacs008_supplementary_accounts_must_match_iban_bindings() {
    assert_payment_supplementary_accounts_match(&PaymentTestRail::Pacs008);
}

#[test]
fn pacs008_enforces_currency_cap_and_asset_binding() {
    assert_payment_currency_cap_and_asset_binding(&PaymentTestRail::Pacs008);
}

#[test]
fn pacs008_rejects_unknown_bic() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs008,
        &PaymentIdentifierFailure::UnknownBic,
    );
}

#[test]
fn pacs008_rejects_unmapped_iban() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs008,
        &PaymentIdentifierFailure::UnmappedIban,
    );
}

#[test]
fn pacs008_rejects_unbound_currency() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs008,
        &PaymentIdentifierFailure::UnboundCurrency,
    );
}

#[test]
fn build_pacs009_payload_extracts_transfer() {
    let runtime = sample_runtime();
    let msg = parse_message(
        "pacs.009",
        b"BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=SECU\nSplmtryData/SourceAccountAddress=0xdebtor\nSplmtryData/TargetAccountAddress=0xcreditor",
    )
    .expect_value();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let (payload, context) = runtime
        .build_pacs009_payload(&msg, &world_view, 10_000, &chain_id, &telemetry)
        .expect_value();
    assert_eq!(context.ledger_id.as_deref(), Some(chain_id.as_str()));
    let (_expected_account, canonical_account, _) = sample_account_bundle();
    assert_eq!(
        context.source_account_id.as_deref(),
        Some(canonical_account.as_str())
    );
    assert_eq!(
        context.target_account_id.as_deref(),
        Some(canonical_account.as_str())
    );
    let asset_definition = sample_asset_definition_literal();
    assert_eq!(
        context.asset_definition_id.as_deref(),
        Some(asset_definition.as_str())
    );

    runtime
        .sign_transaction_payload(payload.clone())
        .expect_value()
        .verify_signature()
        .expect_value();
    let metadata = &payload.metadata;
    let purpose_key = Name::from_str("iso20022_category_purpose").unwrap();
    let stored_purpose = metadata
        .get(&purpose_key)
        .and_then(|json| json.try_into_any_norito::<String>().ok())
        .expect_value();
    assert_eq!(stored_purpose, "SECU");
}
