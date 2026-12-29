#[test]
fn pacs009_supplementary_accounts_must_match_iban_bindings() {
    assert_payment_supplementary_accounts_match(&PaymentTestRail::Pacs009);
}

#[test]
fn pacs009_enforces_currency_cap_and_asset_binding() {
    assert_payment_currency_cap_and_asset_binding(&PaymentTestRail::Pacs009);
}

#[test]
fn pacs009_requires_securities_purpose() {
    let runtime = sample_runtime();
    let msg = parse_message(
        "pacs.009",
        b"BizMsgIdr=b1\nMsgDefIdr=pacs.009.001.10\nCreDtTm=2024-01-01T12:00:00Z\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF\nPurp=OTHR",
    )
    .expect_value();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let err = runtime
        .build_pacs009_payload(&msg, &world_view, 10_000, &chain_id, &telemetry)
        .expect_error();
    match err {
        MsgError::InvalidValue { field, kind } => {
            assert_eq!(field, "Purp");
            assert_eq!(kind, InvalidValueKind::Enum);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn pacs009_rejects_unmapped_iban() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs009,
        &PaymentIdentifierFailure::UnmappedIban,
    );
}

#[test]
fn pacs009_rejects_unbound_currency() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs009,
        &PaymentIdentifierFailure::UnboundCurrency,
    );
}

#[test]
fn pacs009_rejects_unknown_bic() {
    assert_payment_identifier_rejected(
        &PaymentTestRail::Pacs009,
        &PaymentIdentifierFailure::UnknownBic,
    );
}

#[test]
fn rejected_message_can_be_retried() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("m1"));
    runtime.mark_rejected("m1", Some("missing mapping".to_string()), None);
    assert!(runtime.check_and_record_message("m1"));
}

#[test]
fn status_transitions_are_recorded() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("m2"));
    let pending = runtime.message_status("m2").expect_value();
    assert_eq!(pending.status_label(), "Pending");
    assert!(pending.ledger_id().is_none());
    assert_eq!(pending.pacs002_code(), "ACTC");
    let accepted_update = runtime.mark_accepted("m2", "hash-1");
    assert_eq!(accepted_update.status_label(), "Accepted");
    assert_eq!(accepted_update.transaction_hash(), Some("hash-1"));
    let accepted = runtime.message_status("m2").expect_value();
    assert_eq!(accepted.status_label(), "Accepted");
    assert_eq!(accepted.pacs002_code(), "ACSP");
    assert_eq!(accepted.transaction_hash(), Some("hash-1"));
    runtime.mark_transaction_applied("hash-1", SystemTime::now());
    let settled = runtime.message_status("m2").expect_value();
    assert_eq!(settled.pacs002_code(), "ACSC");
}

#[test]
fn rejected_status_carries_reason() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("m3"));
    runtime.mark_rejected("m3", Some("validation failed".to_string()), None);
    let status = runtime.message_status("m3").expect_value();
    assert_eq!(status.status_label(), "Rejected");
    assert_eq!(status.pacs002_code(), "RJCT");
    assert_eq!(status.detail(), Some("validation failed"));
    assert!(status.transaction_hash().is_none());
}

#[test]
fn message_context_is_preserved_in_status() {
    let runtime = sample_runtime();
    let message_id = "m_ctx";
    assert!(runtime.check_and_record_message(message_id));
    let context = IsoMessageContext {
        ledger_id: Some("ledger-A".to_string()),
        source_account_id: Some("sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76".to_string()),
        ..IsoMessageContext::default()
    };
    runtime.update_message_context(message_id, context.clone());
    runtime.mark_accepted(message_id, "hash-ctx");

    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.ledger_id(), Some("ledger-A"));
    assert_eq!(
        status.source_account_id(),
        Some("sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76")
    );
    assert_eq!(status.transaction_hash(), Some("hash-ctx"));
}

#[test]
fn payment_outbox_xml_uses_durable_amount_currency_and_escapes_reasons() {
    let runtime = sample_runtime();
    let msg = parse_message(
        "pacs.008",
        b"MsgId=m-outbox\nIntrBkSttlmAmt=10.25\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect_value();
    let world = sample_world(None);
    let world_view = world.view();
    let chain_id: ChainId = "test-chain".parse().unwrap();
    let telemetry = MaybeTelemetry::for_tests();
    let (_tx, context) = runtime
        .build_pacs008_payload(&msg, &world_view, 10_000, &chain_id, &telemetry)
        .expect_value();
    assert_eq!(context.settlement_amount(), Some("10.25"));
    assert_eq!(context.settlement_currency(), Some("USD"));

    assert!(runtime.check_and_record_message("m-outbox"));
    runtime.update_message_context("m-outbox", context);
    runtime.mark_rejected(
        "m-outbox",
        Some("return <detail> & audit".to_owned()),
        Some("PRTRY:RETURN<&>"),
    );
    let status = runtime.message_status("m-outbox").expect_value();

    let pacs004 = crate::iso_pacs004_xml(&status).expect_value();
    assert!(pacs004.contains("<RtrdIntrBkSttlmAmt Ccy=\"USD\">10.25</RtrdIntrBkSttlmAmt>"));
    assert!(pacs004.contains("return &lt;detail&gt; &amp; audit"));
    assert!(!pacs004.contains("return <detail> & audit"));
    parse_message("pacs.004", pacs004.as_bytes()).expect_value();

    let camt029 = crate::iso_camt029_xml(&status);
    assert!(camt029.contains("<Conf>CNCL</Conf>"));
    assert!(camt029.contains("RETURN&lt;&amp;&gt;"));
    parse_message("camt.029", camt029.as_bytes()).expect_value();
}

#[test]
fn pacs004_outbox_refuses_missing_settlement_amount_or_currency() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("m-missing-amount"));
    runtime.update_message_context(
        "m-missing-amount",
        IsoMessageContext {
            settlement_currency: Some("USD".to_owned()),
            ..IsoMessageContext::default()
        },
    );
    runtime.mark_rejected("m-missing-amount", Some("return".to_owned()), Some("BE01"));
    let status = runtime.message_status("m-missing-amount").expect_value();
    let err = crate::iso_pacs004_xml(&status).expect_error();
    assert_outbox_error_contains(err, "settlement_amount");

    assert!(runtime.check_and_record_message("m-missing-currency"));
    runtime.update_message_context(
        "m-missing-currency",
        IsoMessageContext {
            settlement_amount: Some("10".to_owned()),
            ..IsoMessageContext::default()
        },
    );
    runtime.mark_rejected(
        "m-missing-currency",
        Some("return".to_owned()),
        Some("BE01"),
    );
    let status = runtime.message_status("m-missing-currency").expect_value();
    let err = crate::iso_pacs004_xml(&status).expect_error();
    assert_outbox_error_contains(err, "settlement_currency");
}

#[test]
fn securities_outbox_xml_uses_sese023_context_and_settlement_state() {
    let runtime = sample_runtime();
    let parsed = parse_message(
        "sese.023",
        b"TxId=SETT-123\nSttlmDt=2025-11-12\nSttlmTpAndAddtlParams/SctiesMvmntTp=DELI\nSttlmTpAndAddtlParams/Pmt=APMT\nSctiesLeg/FinInstrmId=US0378331005\nSctiesLeg/Qty=42\nCashLeg/Amt=1234.56\nCashLeg/Ccy=USD\nDlvrgSttlmPties/Pty/Bic=DEUTDEFF\nDlvrgSttlmPties/Acct=DELIVER-1\nRcvgSttlmPties/Pty/Bic=MARKDEFF\nRcvgSttlmPties/Acct=RECEIVE-1\nPlan/ExecutionOrder=DELIVERY_THEN_PAYMENT\nPlan/Atomicity=ALL_OR_NOTHING",
    )
    .expect_value();
    let message_id =
        Iso20022BridgeRuntime::lifecycle_message_id("sese.023", &parsed).expect_value();
    assert_eq!(message_id, "sese.023:SETT-123");
    assert!(runtime.check_and_record_message(&message_id));
    runtime
        .apply_inbound_lifecycle_message(&message_id, "sese.023", &parsed)
        .expect_value();

    let accepted = runtime.message_status(&message_id).expect_value();
    assert_eq!(accepted.settlement_amount(), Some("1234.56"));
    assert_eq!(accepted.settlement_quantity(), Some("42"));
    let accepted_status = crate::iso_sese024_xml(&accepted);
    assert!(accepted_status.contains("<TxId>SETT-123</TxId>"));
    assert!(accepted_status.contains("<Sts><Cd>ACCP</Cd></Sts>"));
    parse_message("sese.024", accepted_status.as_bytes()).expect_value();

    runtime.mark_hold(&message_id, Some("NORE"));
    let pending = runtime.message_status(&message_id).expect_value();
    let pending_status = crate::iso_sese024_xml(&pending);
    assert!(pending_status.contains("<Sts><Cd>PEND</Cd></Sts>"));
    assert!(pending_status.contains("<Rsn><Cd>NORE</Cd></Rsn>"));
    parse_message("sese.024", pending_status.as_bytes()).expect_value();

    runtime.mark_settled(&message_id, SystemTime::now());
    let settled = runtime.message_status(&message_id).expect_value();
    let confirmation = crate::iso_sese025_xml(&settled).expect_value();
    assert!(confirmation.contains("<TxId>SETT-123</TxId>"));
    assert!(confirmation.contains("<SttlmAmt Ccy=\"USD\">1234.56</SttlmAmt>"));
    assert!(confirmation.contains("<Unit>42</Unit>"));
    assert!(confirmation.contains("<ExecutionOrder>DELIVERY_THEN_PAYMENT</ExecutionOrder>"));
    parse_message("sese.025", confirmation.as_bytes()).expect_value();
}

#[test]
fn sese025_outbox_refuses_unsettled_or_incomplete_records() {
    let runtime = sample_runtime();
    assert!(runtime.check_and_record_message("sese.023:INCOMPLETE"));
    runtime.update_message_context(
        "sese.023:INCOMPLETE",
        IsoMessageContext {
            settlement_amount: Some("15".to_owned()),
            settlement_currency: Some("USD".to_owned()),
            settlement_quantity: Some("1".to_owned()),
            settlement_movement_type: Some("DELI".to_owned()),
            settlement_payment_type: Some("APMT".to_owned()),
            plan_execution_order: Some("DELIVERY_THEN_PAYMENT".to_owned()),
            plan_atomicity: Some("ALL_OR_NOTHING".to_owned()),
            ..IsoMessageContext::default()
        },
    );
    let pending = runtime.message_status("sese.023:INCOMPLETE").expect_value();
    let err = crate::iso_sese025_xml(&pending).expect_error();
    assert_outbox_error_contains(err, "requires a settled");

    runtime.mark_settled("sese.023:INCOMPLETE", SystemTime::now());
    runtime.update_message_context(
        "sese.023:INCOMPLETE",
        IsoMessageContext {
            settlement_amount: Some("15".to_owned()),
            settlement_currency: Some("USD".to_owned()),
            settlement_quantity: Some("1".to_owned()),
            settlement_movement_type: Some("DELI".to_owned()),
            settlement_payment_type: Some("APMT".to_owned()),
            plan_execution_order: Some("DELIVERY_THEN_PAYMENT".to_owned()),
            ..IsoMessageContext::default()
        },
    );
    runtime.mark_settled("sese.023:INCOMPLETE", SystemTime::now());
    let incomplete = runtime.message_status("sese.023:INCOMPLETE").expect_value();
    let err = crate::iso_sese025_xml(&incomplete).expect_error();
    assert_outbox_error_contains(err, "plan_atomicity");
}

#[test]
fn queued_message_reports_acsp() {
    let runtime = sample_runtime();
    let message_id = "m_queue";
    assert!(runtime.check_and_record_message(message_id));
    runtime.mark_queued(message_id);
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "ACSP");
    assert_eq!(status.derived_status(), Pacs002Status::Acsp);
}

#[test]
fn hold_message_reports_pdng() {
    let runtime = sample_runtime();
    let message_id = "m_hold";
    assert!(runtime.check_and_record_message(message_id));
    runtime.mark_hold(message_id, Some("PDNG"));
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "PDNG");
    assert_eq!(status.hold_reason_code(), Some("PDNG"));
}

#[test]
fn change_message_reports_acwc() {
    let runtime = sample_runtime();
    let message_id = "m_acwc";
    assert!(runtime.check_and_record_message(message_id));
    runtime.add_change_reason_code(message_id, "VAL_DATE_SHIFT");
    runtime.add_change_reason_code(message_id, "VAL_DATE_SHIFT");
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "ACWC");
    assert_eq!(
        status.change_reason_codes(),
        &["VAL_DATE_SHIFT".to_owned()][..]
    );
}

#[test]
fn transaction_rejection_marks_message() {
    let runtime = sample_runtime();
    let message_id = "m_reject";
    assert!(runtime.check_and_record_message(message_id));
    runtime.mark_accepted(message_id, "tx-reject");
    let reason = TransactionRejectionReason::LimitCheck(TransactionLimitError {
        reason: "too many instructions".to_owned(),
    });
    runtime.mark_transaction_rejected("tx-reject", Some(&reason));
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "RJCT");
    assert_eq!(status.rejection_reason_code(), Some("BE01"));
    assert_eq!(
        status.detail(),
        Some("Transaction limit check failed: too many instructions"),
    );
}

#[test]
fn axt_rejection_produces_prtry_code_and_detail() {
    let runtime = sample_runtime();
    let message_id = "m_axt_reject";
    assert!(runtime.check_and_record_message(message_id));
    runtime.mark_accepted(message_id, "tx-axt");
    let ctx = AxtRejectContext {
        reason: AxtRejectReason::HandleEra,
        dataspace: Some(DataSpaceId::new(11)),
        lane: Some(LaneId::new(2)),
        snapshot_version: Some(99),
        detail: "handle era below policy minimum".to_owned(),
        next_min_handle_era: Some(7),
        next_min_sub_nonce: Some(4),
    };
    let reason = TransactionRejectionReason::Validation(ValidationFail::AxtReject(ctx));
    runtime.mark_transaction_rejected("tx-axt", Some(&reason));
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "RJCT");
    assert_eq!(status.rejection_reason_code(), Some("PRTRY:AXT_HANDLE_ERA"));
    let detail = status.detail().expect_value();
    assert!(
        detail.contains("AXT rejection"),
        "detail missing AXT label: {detail}"
    );
    assert!(
        detail.contains("snapshot_version=99"),
        "detail missing snapshot version: {detail}"
    );
    assert!(
        detail.contains("dsid=11") && detail.contains("lane=2"),
        "detail missing ids: {detail}"
    );
    assert!(
        detail.contains("next_min_handle_era=7") && detail.contains("next_min_sub_nonce=4"),
        "detail missing hints: {detail}"
    );
}

#[test]
fn transaction_expiry_marks_message() {
    let runtime = sample_runtime();
    let message_id = "m_expired";
    assert!(runtime.check_and_record_message(message_id));
    runtime.mark_accepted(message_id, "tx-expired");
    runtime.mark_transaction_expired("tx-expired");
    let status = runtime.message_status(message_id).expect_value();
    assert_eq!(status.pacs002_code(), "RJCT");
    assert_eq!(status.rejection_reason_code(), Some("ED07"));
    assert_eq!(
        status.detail(),
        Some("transaction expired before admission")
    );
}

#[test]
fn lifecycle_rejects_replayed_payload_hash() {
    let runtime = sample_runtime();
    let first = test_metadata(
        "pacs.002",
        Some("status-1".to_owned()),
        None,
        "same-payload-hash".to_owned(),
    );
    let replay = test_metadata(
        "pacs.002",
        Some("status-2".to_owned()),
        None,
        "same-payload-hash".to_owned(),
    );

    assert!(runtime.check_and_record_inbound("status-1", first));
    assert!(!runtime.check_and_record_inbound("status-2", replay));
}

#[test]
fn lifecycle_pacs002_settles_known_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-1", "pacs.008");
    runtime.mark_accepted("orig-1", "tx-orig-1");
    let parsed =
        parse_message("pacs.002", b"MsgId=status-1\nOrgnlMsgId=orig-1\nTxSts=ACSC").expect_value();
    let metadata = runtime
        .validate_profile_submission(runtime.default_profile(), "pacs.002", &parsed, b"pacs2")
        .expect_value();
    let lifecycle_id =
        Iso20022BridgeRuntime::lifecycle_message_id("pacs.002", &parsed).expect_value();

    assert_eq!(lifecycle_id, "status-1");
    assert!(runtime.check_and_record_inbound(&lifecycle_id, metadata));
    let outcome = runtime
        .apply_inbound_lifecycle_message(&lifecycle_id, "pacs.002", &parsed)
        .expect_value();

    assert_eq!(outcome.referenced_message_id(), Some("orig-1"));
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("ACSC"));
    assert_eq!(outcome.action(), "marked_settled");
    assert_message_status_label(&runtime, "status-1", "Accepted");
    assert_message_pacs002_code(&runtime, "orig-1", "ACSC");
}

#[test]
fn checked_in_pacs002_fixture_settles_known_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "STATUS-ORIG-1", "pacs.008");
    runtime.mark_accepted("STATUS-ORIG-1", "tx-status-orig-1");
    let parsed = parse_message("pacs.002", PACS002_FIXTURE_XML.as_bytes()).expect_value();
    let metadata = runtime
        .validate_profile_submission(
            runtime.default_profile(),
            "pacs.002",
            &parsed,
            PACS002_FIXTURE_XML.as_bytes(),
        )
        .expect_value();
    let lifecycle_id =
        Iso20022BridgeRuntime::lifecycle_message_id("pacs.002", &parsed).expect_value();
    assert_eq!(lifecycle_id, "STATUS-FIXTURE-1");
    assert!(runtime.check_and_record_inbound(&lifecycle_id, metadata));
    let outcome = runtime
        .apply_inbound_lifecycle_message(&lifecycle_id, "pacs.002", &parsed)
        .expect_value();

    assert_eq!(outcome.referenced_message_id(), Some("STATUS-ORIG-1"));
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("ACSC"));
    assert_eq!(outcome.action(), "marked_settled");
    assert_message_pacs002_code(&runtime, "STATUS-ORIG-1", "ACSC");
    assert_message_status_label(&runtime, &lifecycle_id, "Accepted");
}

#[test]
fn lifecycle_pacs002_uses_group_header_msgid_not_transaction_status_id() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-status-shadow", "pacs.008");
    runtime.mark_accepted("orig-status-shadow", "tx-status-shadow");
    let payload = br#"
<pacs:Document xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">
  <pacs:FIToFIPmtStsRpt>
<pacs:GrpHdr>
  <pacs:MsgId>status-group-id</pacs:MsgId>
  <pacs:CreDtTm>2025-01-01T00:10:00Z</pacs:CreDtTm>
</pacs:GrpHdr>
<pacs:OrgnlGrpInfAndSts>
  <pacs:OrgnlMsgId>orig-status-shadow</pacs:OrgnlMsgId>
  <pacs:OrgnlMsgNmId>pacs.008.001.08</pacs:OrgnlMsgNmId>
</pacs:OrgnlGrpInfAndSts>
<pacs:TxInfAndSts>
  <pacs:StsId>status-transaction-shadow</pacs:StsId>
  <pacs:TxSts>ACSC</pacs:TxSts>
</pacs:TxInfAndSts>
  </pacs:FIToFIPmtStsRpt>
</pacs:Document>
"#;
    let parsed = parse_message("pacs.002", payload).expect_value();
    let metadata = runtime
        .validate_profile_submission(runtime.default_profile(), "pacs.002", &parsed, payload)
        .expect_value();
    let lifecycle_id =
        Iso20022BridgeRuntime::lifecycle_message_id("pacs.002", &parsed).expect_value();

    assert_eq!(metadata.business_message_id(), Some("status-group-id"));
    assert_eq!(
        parsed.field_text("StsId"),
        Some("status-transaction-shadow")
    );
    assert_eq!(lifecycle_id, "status-group-id");
    assert!(runtime.check_and_record_inbound(&lifecycle_id, metadata));
    assert!(!runtime.check_and_record_message("status-group-id"));
    assert!(runtime.check_and_record_message("status-transaction-shadow"));
    let outcome = runtime
        .apply_inbound_lifecycle_message(&lifecycle_id, "pacs.002", &parsed)
        .expect_value();

    assert_eq!(outcome.referenced_message_id(), Some("orig-status-shadow"));
    assert_eq!(outcome.action(), "marked_settled");
    assert_message_pacs002_code(&runtime, "orig-status-shadow", "ACSC");
}

#[test]
fn lifecycle_pacs002_ignores_non_payment_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-status-securities", "sese.023");
    runtime.mark_accepted("orig-status-securities", "tx-status-securities");
    let parsed = parse_message(
        "pacs.002",
        b"MsgId=status-securities\nOrgnlMsgId=orig-status-securities\nTxSts=ACSC",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "pacs.002", &parsed);

    assert_eq!(
        outcome.referenced_message_id(),
        Some("orig-status-securities")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.action(), "ignored_profile_mismatch");
    assert_message_pacs002_code(&runtime, "orig-status-securities", "ACSP");
}

#[test]
fn lifecycle_pacs004_marks_original_returned() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-return", "pacs.008");
    runtime.mark_accepted("orig-return", "tx-return");
    let parsed = parse_message(
        "pacs.004",
        b"MsgId=return-1\nCreDtTm=2025-01-01T00:00:00Z\nOrgnlGrpInf/OrgnlMsgId=orig-return\nTxInf[0]/OrgnlInstrId=instr-1\nTxInf[0]/RtrdInstdAmt=10.00\nTxInf[0]/RtrdInstdAmtCcy=USD\nTxInf[0]/RtrdRsn/Cd=AC01",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "pacs.004", &parsed);

    assert_eq!(outcome.referenced_message_id(), Some("orig-return"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("AC01"));
    assert_eq!(outcome.action(), "marked_returned");
    let original = runtime.message_status("orig-return").expect_value();
    assert_eq!(original.status_label(), "Rejected");
    assert_eq!(original.rejection_reason_code(), Some("AC01"));
    assert_eq!(
        original.detail(),
        Some("payment returned by inbound pacs.004")
    );
    let lifecycle = runtime.message_status("return-1").expect_value();
    assert_eq!(lifecycle.status_label(), "Accepted");
    assert_eq!(lifecycle.pacs002_code(), "ACSP");
    assert_eq!(
        lifecycle.detail(),
        Some("recorded inbound ISO 20022 pacs.004 lifecycle message")
    );
}

#[test]
fn checked_in_pacs004_fixture_marks_original_returned() {
    let runtime = sample_runtime();
    record_original(&runtime, "ORIGINAL-008", "pacs.008");
    runtime.mark_accepted("ORIGINAL-008", "tx-original-008");
    let parsed = parse_message("pacs.004", PACS004_FIXTURE_XML.as_bytes()).expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "pacs.004", &parsed);
    assert_eq!(lifecycle_id, "RETURN-FIXTURE-1");

    assert_eq!(outcome.referenced_message_id(), Some("ORIGINAL-008"));
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("RJCT"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("AC01"));
    assert_eq!(outcome.action(), "marked_returned");
    let original = runtime.message_status("ORIGINAL-008").expect_value();
    assert_eq!(original.status_label(), "Rejected");
    assert_eq!(original.pacs002_code(), "RJCT");
    assert_eq!(original.rejection_reason_code(), Some("AC01"));
    assert_eq!(
        original.detail(),
        Some("payment returned by inbound pacs.004")
    );
    assert_message_status_label(&runtime, &lifecycle_id, "Accepted");
}

#[test]
fn lifecycle_camt056_marks_known_original_pending_cancellation() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-cancel", "pacs.008");
    runtime.mark_accepted("orig-cancel", "tx-cancel");
    let parsed = parse_message(
        "camt.056",
        b"Assgnmt/Id=cancel-2\nAssgnmt/CreDtTm=2025-01-01T00:00:00Z\nUndrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId=orig-cancel\nUndrlyg/TxInf/CxlRsnInf/Rsn/Cd=CUST\nUndrlyg/TxInf/CxlRsnInf/AddtlInf=customer requested recall",
    )
    .expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "camt.056", &parsed);
    assert_eq!(lifecycle_id, "cancel-2");

    assert_eq!(outcome.referenced_message_id(), Some("orig-cancel"));
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("PDNG"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("CUST"));
    assert_eq!(outcome.action(), "marked_cancellation_requested");
    let original = runtime.message_status("orig-cancel").expect_value();
    assert_eq!(original.status_label(), "Pending");
    assert_eq!(original.pacs002_code(), "PDNG");
    assert_eq!(original.hold_reason_code(), Some("CUST"));
    assert!(
        original
            .change_reason_codes()
            .iter()
            .any(|code| code == "CANCELLATION_REQUESTED"),
        "expected cancellation reason to be recorded: {:?}",
        original.change_reason_codes()
    );
    let lifecycle = runtime.message_status("cancel-2").expect_value();
    assert_eq!(lifecycle.status_label(), "Accepted");
    assert_eq!(
        lifecycle.detail(),
        Some("recorded inbound ISO 20022 camt.056 lifecycle message")
    );
}

#[test]
fn checked_in_camt056_fixture_marks_original_pending_cancellation() {
    let runtime = sample_runtime();
    record_original(&runtime, "CANCEL-ORIG-1", "pacs.008");
    runtime.mark_accepted("CANCEL-ORIG-1", "tx-cancel-orig-1");
    let parsed = parse_message("camt.056", CAMT056_FIXTURE_XML.as_bytes()).expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "camt.056", &parsed);
    assert_eq!(lifecycle_id, "CANCEL-FIXTURE-1");

    assert_eq!(outcome.referenced_message_id(), Some("CANCEL-ORIG-1"));
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("PDNG"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("CUST"));
    assert_eq!(outcome.action(), "marked_cancellation_requested");
    let original = runtime.message_status("CANCEL-ORIG-1").expect_value();
    assert_eq!(original.status_label(), "Pending");
    assert_eq!(original.pacs002_code(), "PDNG");
    assert_eq!(original.hold_reason_code(), Some("CUST"));
    assert!(
        original
            .change_reason_codes()
            .iter()
            .any(|code| code == "CANCELLATION_REQUESTED"),
        "expected cancellation reason to be recorded: {:?}",
        original.change_reason_codes()
    );
    assert_message_status_label(&runtime, &lifecycle_id, "Accepted");
}

#[test]
fn lifecycle_pacs004_ignores_non_payment_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-return-securities", "sese.023");
    runtime.mark_accepted("orig-return-securities", "tx-return-securities");
    let parsed = parse_message(
        "pacs.004",
        b"MsgId=return-securities\nCreDtTm=2025-01-01T00:00:00Z\nOrgnlGrpInf/OrgnlMsgId=orig-return-securities\nTxInf[0]/OrgnlInstrId=instr-1\nTxInf[0]/RtrdInstdAmt=10.00\nTxInf[0]/RtrdInstdAmtCcy=USD\nTxInf[0]/RtrdRsn/Cd=AC01",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "pacs.004", &parsed);

    assert_eq!(
        outcome.referenced_message_id(),
        Some("orig-return-securities")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.action(), "ignored_profile_mismatch");
    let original = runtime
        .message_status("orig-return-securities")
        .expect_value();
    assert_eq!(original.status_label(), "Accepted");
    assert_eq!(original.pacs002_code(), "ACSP");
    assert_eq!(original.rejection_reason_code(), None);
}

#[test]
fn lifecycle_pacs004_rejects_conflicting_original_references() {
    let runtime = sample_runtime();
    for original_id in ["orig-return-a", "orig-return-b"] {
        record_original(&runtime, original_id, "pacs.008");
        runtime.mark_accepted(original_id, &format!("tx-{original_id}"));
    }
    let parsed = parse_message(
        "pacs.004",
        b"MsgId=return-conflict\nCreDtTm=2025-01-01T00:00:00Z\nOrgnlGrpInf/OrgnlMsgId=orig-return-a\nTxInf[0]/OrgnlGrpInf/OrgnlMsgId=orig-return-b\nTxInf[0]/OrgnlInstrId=instr-1\nTxInf[0]/RtrdInstdAmt=10.00\nTxInf[0]/RtrdInstdAmtCcy=USD\nTxInf[0]/RtrdRsn/Cd=AC01",
    )
    .expect_value();

    Iso20022BridgeRuntime::lifecycle_message_id("pacs.004", &parsed).expect_validation_failed(
        "conflicting pacs.004 references must reject lifecycle id derivation",
    );
    runtime
        .apply_inbound_lifecycle_message("return-conflict", "pacs.004", &parsed)
        .expect_validation_failed(
            "conflicting pacs.004 references must not apply to either original",
        );
    for original_id in ["orig-return-a", "orig-return-b"] {
        let status = runtime.message_status(original_id).expect_value();
        assert_eq!(status.status_label(), "Accepted");
        assert_eq!(status.pacs002_code(), "ACSP");
        assert_eq!(status.rejection_reason_code(), None);
    }
}

#[test]
fn lifecycle_camt056_records_unknown_original_without_creating_it() {
    let runtime = sample_runtime();
    let parsed = parse_message(
        "camt.056",
        b"Assgnmt/Id=cancel-1\nAssgnmt/CreDtTm=2025-01-01T00:00:00Z\nUndrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId=missing-original\nUndrlyg/TxInf/CxlRsnInf/Rsn/Cd=CUST",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "camt.056", &parsed);

    assert_eq!(outcome.referenced_message_id(), Some("missing-original"));
    assert!(!outcome.referenced_message_known());
    assert_eq!(outcome.action(), "recorded");
    assert!(runtime.message_status("missing-original").is_none());
    assert_message_status_label(&runtime, "cancel-1", "Accepted");
}

#[test]
fn lifecycle_camt056_ignores_non_payment_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "orig-cancel-securities", "sese.023");
    runtime.mark_accepted("orig-cancel-securities", "tx-cancel-securities");
    let parsed = parse_message(
        "camt.056",
        b"Assgnmt/Id=cancel-securities\nAssgnmt/CreDtTm=2025-01-01T00:00:00Z\nUndrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId=orig-cancel-securities\nUndrlyg/TxInf/CxlRsnInf/Rsn/Cd=CUST",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "camt.056", &parsed);

    assert_eq!(
        outcome.referenced_message_id(),
        Some("orig-cancel-securities")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.action(), "ignored_profile_mismatch");
    let original = runtime
        .message_status("orig-cancel-securities")
        .expect_value();
    assert_eq!(original.pacs002_code(), "ACSP");
    assert_eq!(original.hold_reason_code(), None);
    assert!(original.change_reason_codes().is_empty());
}

#[test]
fn lifecycle_camt056_rejects_conflicting_original_references() {
    let runtime = sample_runtime();
    for original_id in ["orig-cancel-a", "orig-cancel-b"] {
        record_original(&runtime, original_id, "pacs.008");
        runtime.mark_accepted(original_id, &format!("tx-{original_id}"));
    }
    let parsed = parse_message(
        "camt.056",
        b"Assgnmt/Id=cancel-conflict\nAssgnmt/CreDtTm=2025-01-01T00:00:00Z\nUndrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId=orig-cancel-a\nUndrlyg/TxInf[1]/OrgnlGrpInf/OrgnlMsgId=orig-cancel-b\nUndrlyg/TxInf/CxlRsnInf/Rsn/Cd=CUST",
    )
    .expect_value();

    Iso20022BridgeRuntime::lifecycle_message_id("camt.056", &parsed).expect_validation_failed(
        "conflicting camt.056 references must reject lifecycle id derivation",
    );
    runtime
        .apply_inbound_lifecycle_message("cancel-conflict", "camt.056", &parsed)
        .expect_validation_failed(
            "conflicting camt.056 references must not apply to either original",
        );
    for original_id in ["orig-cancel-a", "orig-cancel-b"] {
        let status = runtime.message_status(original_id).expect_value();
        assert_eq!(status.status_label(), "Accepted");
        assert_eq!(status.pacs002_code(), "ACSP");
        assert_eq!(status.hold_reason_code(), None);
        assert!(status.change_reason_codes().is_empty());
    }
}

#[test]
fn lifecycle_sese024_marks_prefixed_settlement_instruction_pending() {
    let runtime = sample_runtime();
    record_original(&runtime, "sese.023:settle-status", "sese.023");
    let parsed = parse_message(
        "sese.024",
        b"TxId=settle-status\nSttlmDt=2025-01-02\nSttlmSts=PEND\nRsnCd=NORE\nAddtlInf=awaiting matching",
    )
    .expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "sese.024", &parsed);
    assert_eq!(lifecycle_id, "sese.024:settle-status");

    assert_eq!(
        outcome.referenced_message_id(),
        Some("sese.023:settle-status")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.lifecycle_status_code(), Some("PEND"));
    assert_eq!(outcome.lifecycle_reason_code(), Some("NORE"));
    assert_eq!(outcome.action(), "marked_pending");
    let original = runtime
        .message_status("sese.023:settle-status")
        .expect_value();
    assert_eq!(original.status_label(), "Pending");
    assert_eq!(original.pacs002_code(), "PDNG");
    assert_eq!(original.hold_reason_code(), Some("NORE"));
    let lifecycle = runtime.message_status(&lifecycle_id).expect_value();
    assert_eq!(lifecycle.status_label(), "Accepted");
    assert_eq!(
        lifecycle.detail(),
        Some("recorded inbound ISO 20022 sese.024 lifecycle message")
    );
}

#[test]
fn lifecycle_sese024_records_unknown_original_without_creating_it() {
    let runtime = sample_runtime();
    let parsed = parse_message(
        "sese.024",
        b"TxId=missing-status\nSttlmSts=PART\nRsnCd=NARR",
    )
    .expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "sese.024", &parsed);
    assert_eq!(lifecycle_id, "sese.024:missing-status");

    assert_eq!(
        outcome.referenced_message_id(),
        Some("sese.023:missing-status")
    );
    assert!(!outcome.referenced_message_known());
    assert_eq!(outcome.action(), "recorded");
    assert!(runtime.message_status("sese.023:missing-status").is_none());
    assert_message_status_label(&runtime, &lifecycle_id, "Accepted");
}

#[test]
fn lifecycle_sese024_ignores_non_settlement_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "sese.023:settle-status-wrong-family", "pacs.008");
    runtime.mark_accepted("sese.023:settle-status-wrong-family", "tx-wrong-family");
    let parsed = parse_message(
        "sese.024",
        b"TxId=settle-status-wrong-family\nSttlmSts=PEND\nRsnCd=NORE",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "sese.024", &parsed);

    assert_eq!(
        outcome.referenced_message_id(),
        Some("sese.023:settle-status-wrong-family")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.action(), "ignored_profile_mismatch");
    let original = runtime
        .message_status("sese.023:settle-status-wrong-family")
        .expect_value();
    assert_eq!(original.status_label(), "Accepted");
    assert_eq!(original.pacs002_code(), "ACSP");
    assert_eq!(original.hold_reason_code(), None);
}

#[test]
fn lifecycle_sese024_rejects_conflicting_settlement_references() {
    let runtime = sample_runtime();
    for original_id in ["sese.023:settle-status-a", "sese.023:settle-status-b"] {
        record_original(&runtime, original_id, "sese.023");
    }
    let parsed = parse_message(
        "sese.024",
        b"TxId=settle-status-a\nSttlmTx/TxId=settle-status-b\nSttlmSts=PEND\nRsnCd=NORE",
    )
    .expect_value();

    Iso20022BridgeRuntime::lifecycle_message_id("sese.024", &parsed).expect_validation_failed(
        "conflicting sese.024 references must reject lifecycle id derivation",
    );
    runtime
        .apply_inbound_lifecycle_message("sese.024:settle-status-a", "sese.024", &parsed)
        .expect_validation_failed(
            "conflicting sese.024 references must not apply to either original",
        );
    for original_id in ["sese.023:settle-status-a", "sese.023:settle-status-b"] {
        let status = runtime.message_status(original_id).expect_value();
        assert_eq!(status.pacs002_code(), "ACTC");
        assert_eq!(status.hold_reason_code(), None);
    }
}

#[test]
fn lifecycle_sese025_confirms_prefixed_settlement_instruction() {
    let runtime = sample_runtime();
    record_original(&runtime, "sese.023:settle-1", "sese.023");
    let parsed = parse_message(
        "sese.025",
        b"TxId=settle-1\nSttlmDt=2025-01-02\nSttlmTpAndAddtlParams/SctiesMvmntTp=DELI\nSttlmTpAndAddtlParams/Pmt=APMT\nConfSts=ACCP\nSttlmQty=100\nSttlmAmt=25.00\nSttlmCcy=USD\nPlan/ExecutionOrder=DELIVERY_THEN_PAYMENT\nPlan/Atomicity=ALL_OR_NOTHING",
    )
    .expect_value();
    let (lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "sese.025", &parsed);
    assert_eq!(lifecycle_id, "sese.025:settle-1");

    assert_eq!(outcome.referenced_message_id(), Some("sese.023:settle-1"));
    assert_eq!(outcome.action(), "marked_settled");
    assert_message_pacs002_code(&runtime, "sese.023:settle-1", "ACSC");
}

#[test]
fn lifecycle_sese025_ignores_non_settlement_original() {
    let runtime = sample_runtime();
    record_original(&runtime, "sese.023:settle-wrong-family", "pacs.008");
    runtime.mark_accepted("sese.023:settle-wrong-family", "tx-wrong-family");
    let parsed = parse_message(
        "sese.025",
        b"TxId=settle-wrong-family\nSttlmDt=2025-01-02\nSttlmTpAndAddtlParams/SctiesMvmntTp=DELI\nSttlmTpAndAddtlParams/Pmt=APMT\nConfSts=ACCP\nSttlmQty=100\nSttlmAmt=25.00\nSttlmCcy=USD\nPlan/ExecutionOrder=DELIVERY_THEN_PAYMENT\nPlan/Atomicity=ALL_OR_NOTHING",
    )
    .expect_value();
    let (_lifecycle_id, outcome) = apply_test_lifecycle(&runtime, "sese.025", &parsed);

    assert_eq!(
        outcome.referenced_message_id(),
        Some("sese.023:settle-wrong-family")
    );
    assert!(outcome.referenced_message_known());
    assert_eq!(outcome.action(), "ignored_profile_mismatch");
    assert_message_pacs002_code(&runtime, "sese.023:settle-wrong-family", "ACSP");
}

#[test]
fn lifecycle_sese025_rejects_conflicting_settlement_references() {
    let runtime = sample_runtime();
    for original_id in ["sese.023:settle-a", "sese.023:settle-b"] {
        record_original(&runtime, original_id, "sese.023");
    }
    let parsed = parse_message(
        "sese.025",
        b"TxId=settle-a\nSttlmTx/TxId=settle-b\nSttlmDt=2025-01-02\nSttlmTpAndAddtlParams/SctiesMvmntTp=DELI\nSttlmTpAndAddtlParams/Pmt=APMT\nConfSts=ACCP\nSttlmQty=100\nSttlmAmt=25.00\nSttlmCcy=USD\nPlan/ExecutionOrder=DELIVERY_THEN_PAYMENT\nPlan/Atomicity=ALL_OR_NOTHING",
    )
    .expect_value();

    Iso20022BridgeRuntime::lifecycle_message_id("sese.025", &parsed).expect_validation_failed(
        "conflicting sese.025 references must reject lifecycle id derivation",
    );
    runtime
        .apply_inbound_lifecycle_message("sese.025:settle-a", "sese.025", &parsed)
        .expect_validation_failed(
            "conflicting sese.025 references must not apply to either original",
        );
    for original_id in ["sese.023:settle-a", "sese.023:settle-b"] {
        assert_eq!(
            runtime
                .message_status(original_id)
                .expect_value()
                .pacs002_code(),
            "ACTC"
        );
    }
}
