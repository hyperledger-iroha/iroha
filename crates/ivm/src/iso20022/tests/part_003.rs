#[test]
fn parse_sample_pacs009_envelope() {
    assert_validated("pacs.009.001.10", SAMPLE_PACS009_ENVELOPE_XML);
    assert_eq!(
        msg_get("BizMsgIdr").as_deref(),
        Some(b"BAH-PACS009-1".as_ref())
    );
    assert_eq!(
        msg_get("MsgDefIdr").as_deref(),
        Some(b"pacs.009.001.10".as_ref())
    );
    assert_eq!(
        msg_get("CreDtTm").as_deref(),
        Some(b"2025-11-12T09:34:09Z".as_ref())
    );
    assert_eq!(msg_get("InstgAgt").as_deref(), Some(b"DEUTDEFF".as_ref()));
    assert_eq!(msg_get("InstdAgt").as_deref(), Some(b"MARKDEFF".as_ref()));
    assert_eq!(
        msg_get("DbtrAcct").as_deref(),
        Some(b"GB82WEST12345698765432".as_ref())
    );
    assert_eq!(
        msg_get("CdtrAcct").as_deref(),
        Some(b"GB33BUKB20201555555555".as_ref())
    );
}

#[test]
fn parse_sample_pacs002_auth_allows_missing_txsts() {
    assert_validated("pacs.002.001.10", SAMPLE_PACS002_AUTH_XML);
    assert_eq!(
        msg_get("MsgId").as_deref(),
        Some(b"ISO-PACS002-AUTH".as_ref())
    );
    assert_eq!(
        msg_get("OrgnlMsgId").as_deref(),
        Some(b"ISO-SAMPLE-008".as_ref())
    );
}

#[test]
fn parse_sese024_status_advice_lifecycle_fields() {
    let xml = r#"
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:sese.024.001.10">
  <SctiesSttlmTxStsAdvc>
    <TxId>SETTLEMENT-123</TxId>
    <SttlmTxSts>
      <Sts><Cd>SETT</Cd></Sts>
      <Rsn><Cd>NARR</Cd></Rsn>
      <AddtlInf>settled in CSD</AddtlInf>
    </SttlmTxSts>
  </SctiesSttlmTxStsAdvc>
</Document>
"#;
    assert_validated("sese.024.001.10", xml);
    assert_eq!(msg_get("TxId").as_deref(), Some(b"SETTLEMENT-123".as_ref()));
    assert_eq!(msg_get("SttlmSts").as_deref(), Some(b"SETT".as_ref()));
    assert_eq!(msg_get("RsnCd").as_deref(), Some(b"NARR".as_ref()));
}

#[test]
fn parse_sample_camt052_allows_other_account_id() {
    assert_validated("camt.052.001.08", SAMPLE_CAMT052_XML);
    assert_eq!(
        msg_get("Rpt/Acct/Id").as_deref(),
        Some(b"ALTACCOUNT".as_ref())
    );
}

#[test]
fn parse_sample_camt056_tracks_assignment() {
    assert_validated("camt.056.001.08", SAMPLE_CAMT056_XML);
    assert_eq!(
        msg_get("Assgnmt/Id").as_deref(),
        Some(b"ISO-CAMT056-ASSIGN".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId").as_deref(),
        Some(b"ISO-SAMPLE-008".as_ref())
    );
}

#[test]
fn camt056_fixture_parses_cancellation_fields() {
    assert_validated("camt.056.001.08", CAMT056_FIXTURE);
    assert_eq!(
        msg_get("Assgnmt/Id").as_deref(),
        Some(b"CANCEL-FIXTURE-1".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId").as_deref(),
        Some(b"CANCEL-ORIG-1".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/CxlRsnInf/Rsn/Cd").as_deref(),
        Some(b"CUST".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/CxlRsnInf/AddtlInf").as_deref(),
        Some(b"customer requested recall".as_ref())
    );
}

#[test]
fn camt056_001_09_fixture_parses_cancellation_fields() {
    assert_validated("camt.056.001.09", CAMT056_001_09_FIXTURE);
    assert_eq!(
        msg_get("Assgnmt/Id").as_deref(),
        Some(b"CANCEL-FIXTURE-9".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/OrgnlGrpInf/OrgnlMsgId").as_deref(),
        Some(b"CANCEL-ORIG-9".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/CxlRsnInf/Rsn/Cd").as_deref(),
        Some(b"CUST".as_ref())
    );
    assert_eq!(
        msg_get("Undrlyg/TxInf/CxlRsnInf/AddtlInf").as_deref(),
        Some(b"customer requested recall".as_ref())
    );
}

#[test]
fn parse_camt029_resolution_of_investigation() {
    let xml = r#"
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.029.001.09">
  <RsltnOfInvstgtn>
    <Assgnmt>
      <Id>IROHA-CAMT029-ORIGINAL-1</Id>
      <CreDtTm>2025-11-12T09:34:09Z</CreDtTm>
    </Assgnmt>
    <Sts>
      <Conf>CNCL</Conf>
    </Sts>
    <CxlDtls>
      <OrgnlGrpInf>
        <OrgnlMsgId>ORIGINAL-1</OrgnlMsgId>
        <OrgnlMsgNmId>pacs.009</OrgnlMsgNmId>
      </OrgnlGrpInf>
      <TxInfAndSts>
        <OrgnlInstrId>tx-hash-1</OrgnlInstrId>
        <TxCxlSts>CNCL</TxCxlSts>
        <CxlStsRsnInf>
          <Rsn><Prtry>CANCELLED_BY_LEDGER</Prtry></Rsn>
          <AddtlInf>cancelled by participant request</AddtlInf>
        </CxlStsRsnInf>
      </TxInfAndSts>
    </CxlDtls>
  </RsltnOfInvstgtn>
</Document>
"#;
    assert_validated("camt.029.001.09", xml);
    assert_eq!(
        msg_get("Assgnmt/Id").as_deref(),
        Some(b"IROHA-CAMT029-ORIGINAL-1".as_ref())
    );
    assert_eq!(msg_get("Sts").as_deref(), Some(b"CNCL".as_ref()));
    assert_eq!(
        msg_get("CxlDtls/OrgnlGrpInf/OrgnlMsgId").as_deref(),
        Some(b"ORIGINAL-1".as_ref())
    );
}

#[test]
fn parse_sample_pacs004_return() {
    assert_validated("pacs.004.001.09", SAMPLE_PACS004_XML);
    assert_eq!(
        msg_get("MsgId").as_deref(),
        Some(b"ISO-PACS004-MSG".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdInstdAmt").as_deref(),
        Some(b"10.00".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdInstdAmtCcy").as_deref(),
        Some(b"USD".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/ChrgBr").as_deref(),
        Some(b"SLEV".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdRsn/Prtry").as_deref(),
        Some(b"TechnicalProblem".as_ref())
    );
}

#[test]
fn pacs004_fixture_parses_return_fields() {
    assert_validated("pacs.004.001.09", PACS004_FIXTURE);
    assert_eq!(
        msg_get("MsgId").as_deref(),
        Some(b"RETURN-FIXTURE-1".as_ref())
    );
    assert_eq!(
        msg_get("OrgnlGrpInf/OrgnlMsgId").as_deref(),
        Some(b"ORIGINAL-008".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdInstdAmt").as_deref(),
        Some(b"10.00".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdInstdAmtCcy").as_deref(),
        Some(b"USD".as_ref())
    );
    assert_eq!(
        msg_get("TxInf[0]/RtrdRsn/Cd").as_deref(),
        Some(b"AC01".as_ref())
    );
}

#[test]
fn parse_sample_pacs002_status() {
    assert_validated("pacs.002.001.10", SAMPLE_PACS002_STATUS_XML);
    assert_eq!(
        msg_get("OrgnlMsgId").as_deref(),
        Some(b"ISO-SAMPLE-008".as_ref())
    );
    assert_eq!(msg_get("TxSts").as_deref(), Some(b"ACSP".as_ref()));
}

#[test]
fn pacs002_fixture_parses_status_fields() {
    assert_validated("pacs.002.001.10", PACS002_FIXTURE);
    assert_eq!(
        msg_get("MsgId").as_deref(),
        Some(b"STATUS-FIXTURE-1".as_ref())
    );
    assert_eq!(msg_get("StsId").as_deref(), Some(b"STATUS-TX-1".as_ref()));
    assert_eq!(
        msg_get("OrgnlMsgId").as_deref(),
        Some(b"STATUS-ORIG-1".as_ref())
    );
    assert_eq!(msg_get("TxSts").as_deref(), Some(b"ACSC".as_ref()));
    assert_eq!(
        msg_get("AddtlInf[0]").as_deref(),
        Some(b"settled by fixture report".as_ref())
    );
}

#[test]
fn parse_generated_md_pacs008() {
    let xml = generated_sample("pacs.008.001.08");
    let parsed = parse_message("pacs.008", xml.as_bytes()).expect("parse pacs.008 sample");
    let keys: Vec<String> = parsed.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(
        parsed.field_text("MsgId"),
        Some("ISO-SAMPLE-001"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("Document/FIToFICstmrCdtTrf/CdtTrfTxInf/PmtId/UETR"),
        Some("123e4567-e89b-12d3-a456-426614174000"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("Document/FIToFICstmrCdtTrf/CdtTrfTxInf/ChrgBr"),
        Some("SHAR"),
        "keys={keys:?}"
    );
}

#[test]
fn parse_generated_md_pacs004() {
    let xml = generated_sample("pacs.004.001.09");
    let parsed = parse_message("pacs.004", xml.as_bytes()).expect("parse pacs.004 sample");
    let keys: Vec<String> = parsed.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(
        parsed.field_text("MsgId"),
        Some("ISO-SAMPLE-004"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("OrgnlGrpInf/OrgnlMsgId"),
        Some("ISO-SAMPLE-001"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("TxInf[0]/ChrgBr"),
        Some("SHAR"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("TxInf[0]/RtrdRsn/Prtry"),
        Some("PR01"),
        "keys={keys:?}"
    );
}

#[test]
fn parse_generated_md_pacs002() {
    let xml = generated_sample("pacs.002.001.10");
    let parsed = parse_message("pacs.002", xml.as_bytes()).expect("parse pacs.002 sample");
    let keys: Vec<String> = parsed.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(parsed.field_text("TxSts"), Some("ACSP"), "keys={keys:?}");
    assert_eq!(
        parsed.field_text("Document/FIToFIPmtStsRpt/OrgnlGrpInfAndSts/OrgnlMsgNmId"),
        Some("pacs.008.001.08"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("OrgnlMsgId"),
        Some("ISO-SAMPLE-001"),
        "keys={keys:?}"
    );
}

#[test]
fn parse_generated_md_camt052() {
    let xml = generated_sample("camt.052.001.08");
    reset();
    msg_parse("camt.052", xml.as_bytes()).expect("parse camt.052 sample");
    let valid = msg_validate();
    let failure = take_validation_failure();
    assert!(
        !valid,
        "camt.052 sample should miss Rpt/CreDtTm: {failure:?}"
    );
    assert_eq!(
        msg_get("Rpt/Acct/Id").as_deref(),
        Some(b"ALPHBANK-USD-ACCOUNT-001".as_ref())
    );
    assert_eq!(
        msg_get("Rpt/Ntry[0]/CdtDbtInd").as_deref(),
        Some(b"DBIT".as_ref())
    );
}

#[test]
fn parse_generated_md_camt056() {
    let xml = generated_sample("camt.056.001.08");
    let parsed = parse_message("camt.056", xml.as_bytes()).expect("parse camt.056 sample");
    let keys: Vec<String> = parsed.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(
        parsed.field_text("Document/FIToFIPmtCxlReq/Undrlyg/TxInf/OrgnlUETR"),
        Some("123e4567-e89b-12d3-a456-426614174000"),
        "keys={keys:?}"
    );
    assert_eq!(
        parsed.field_text("Assgnmt/Id"),
        Some("ISO-SAMPLE-056-ASGMT-001"),
        "keys={keys:?}"
    );
}

#[test]
fn versioned_pacs007_supported() {
    reset();
    msg_create("pacs.007.001.09");
    populate_pacs007_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_camt056_supported() {
    reset();
    msg_create("camt.056.001.09");
    populate_camt056_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_pacs004_supported() {
    reset();
    msg_create("pacs.004.001.10");
    populate_pacs004_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_pacs028_supported() {
    reset();
    msg_create("pacs.028.001.09");
    populate_pacs028_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_pacs029_supported() {
    reset();
    msg_create("pacs.029.001.09");
    populate_pacs029_minimal();
    assert!(msg_validate());
}

#[test]
fn sese023_roundtrip_and_norito_snapshot() {
    reset();
    let schema = expected_sese023_schema();
    schema.apply_to_stack();
    assert!(msg_validate());

    let xml = msg_serialize("XML").expect("serialize sese.023");
    let xml_str = String::from_utf8(xml.clone()).expect("utf8");
    assert!(xml_str.contains("ISO20022 message=\"sese.023\""));
    assert!(xml_str.contains("Field path=\"SttlmTpAndAddtlParams/SctiesMvmntTp\""));
    assert!(xml_str.contains("Field path=\"Plan/Atomicity\""));

    let parsed = parse_message("sese.023", &xml).expect("parse sese.023");
    assert_eq!(parsed.field_text("SttlmParams/PrtlSttlmInd"), Some("NPAR"));
    assert_eq!(parsed.field_text("SttlmParams/HldInd"), Some("true"));
    let materialized =
        Sese023::from_parsed(&parsed).expect("materialize sese.023 into Norito schema");
    assert_eq!(schema, materialized);

    let encoded = schema.encode();
    let mut cursor = encoded.as_slice();
    let decoded = Sese023::decode(&mut cursor).expect("decode");
    assert_eq!(schema, decoded);
}

#[test]
fn sese023_requires_movement_and_payment_qualifiers() {
    reset();
    msg_create("sese.023");
    populate_sese023_minimal();
    msg_remove("SttlmTpAndAddtlParams/SctiesMvmntTp");
    assert!(!msg_validate());
    msg_set("SttlmTpAndAddtlParams/SctiesMvmntTp", b"DELI");
    msg_set("SttlmTpAndAddtlParams/Pmt", b"INVALID");
    assert!(!msg_validate());
}

#[test]
fn sese023_missing_execution_order_fails() {
    reset();
    msg_create("sese.023");
    populate_sese023_minimal();
    msg_remove("Plan/ExecutionOrder");
    assert!(!msg_validate());
    msg_set("Plan/ExecutionOrder", b"INVALID");
    assert!(!msg_validate());
}

#[test]
fn sese023_fixture_parses_into_schema() {
    reset();
    let parsed =
        parse_message("sese.023", SESE023_FIXTURE.as_bytes()).expect("parse sese.023 fixture");
    let schema = Sese023::from_parsed(&parsed).expect("materialize sese.023 from fixture");
    assert_eq!(schema, expected_sese023_schema());
}

#[test]
fn sese024_fixture_parses_status_advice_fields() {
    reset();
    let parsed =
        parse_message("sese.024", SESE024_FIXTURE.as_bytes()).expect("parse sese.024 fixture");
    assert_eq!(parsed.field_text("TxId"), Some("DVP-FIXTURE-1"));
    assert_eq!(parsed.field_text("SttlmDt"), Some("2024-02-02"));
    assert_eq!(parsed.field_text("SttlmSts"), Some("PEND"));
    assert_eq!(parsed.field_text("RsnCd"), Some("NORE"));
    assert_eq!(
        parsed.field_text("AddtlInf"),
        Some("awaiting CSD matching confirmation")
    );
}

#[test]
fn sese025_validation_and_serialization() {
    reset();
    let schema = expected_sese025_schema();
    schema.apply_to_stack();
    assert!(msg_validate());
    let xml = msg_serialize("XML").expect("serialize sese.025");
    let parsed = parse_message("sese.025", &xml).expect("parse sese.025");
    let materialized = Sese025::from_parsed(&parsed).expect("materialize sese.025 into schema");
    assert_eq!(materialized, schema);
    assert_eq!(parsed.field_text("ConfSts"), Some("ACCP"));
    assert_eq!(
        parsed.field_text("Plan/Atomicity"),
        Some("COMMIT_SECOND_LEG")
    );
    assert_eq!(
        parsed.field_text("SttlmTpAndAddtlParams/SctiesMvmntTp"),
        Some("RECE")
    );
    assert_eq!(parsed.field_text("SttlmParams/HldInd"), Some("false"));
}

#[test]
fn sese025_requires_plan_fields() {
    reset();
    msg_create("sese.025");
    populate_sese025_minimal();
    msg_remove("Plan/ExecutionOrder");
    assert!(!msg_validate());
    msg_set("Plan/ExecutionOrder", b"PAYMENT_THEN_DELIVERY");
    msg_set("Plan/Atomicity", b"INVALID");
    assert!(!msg_validate());
}

#[test]
fn sese025_fixture_parses_into_schema() {
    reset();
    let parsed =
        parse_message("sese.025", SESE025_FIXTURE.as_bytes()).expect("parse sese.025 fixture");
    let schema = Sese025::from_parsed(&parsed).expect("materialize sese.025 from fixture");
    assert_eq!(schema, expected_sese025_schema());
}

#[test]
fn colr012_roundtrip_and_norito_snapshot() {
    reset();
    let schema = expected_colr012_schema();
    schema.apply_to_stack();
    assert!(msg_validate());

    let xml = msg_serialize("XML").expect("serialize colr.012");
    let parsed = parse_message("colr.012", &xml).expect("parse colr.012");
    assert_eq!(parsed.field_text("Substitution/Haircut"), Some("50"));
    let materialized = Colr012::from_parsed(&parsed).expect("materialize colr.012 into schema");
    assert_eq!(materialized, schema);

    let encoded = schema.encode();
    let mut cursor = encoded.as_slice();
    let decoded = Colr012::decode(&mut cursor).expect("decode");
    assert_eq!(schema, decoded);
}

#[test]
fn colr007_fixture_is_not_supported() {
    reset();
    assert!(parse_message("colr.007", COLR007_FIXTURE.as_bytes()).is_err());
}

#[test]
fn colr012_fixture_parses_into_schema() {
    reset();
    let parsed =
        parse_message("colr.012", COLR012_FIXTURE.as_bytes()).expect("parse colr.012 fixture");
    let schema = Colr012::from_parsed(&parsed).expect("materialize colr.012 from fixture");
    assert_eq!(schema, expected_colr012_schema());
}

#[test]
fn colr012_rejects_unknown_type() {
    reset();
    msg_create("colr.012");
    populate_colr012_minimal();
    msg_set("Substitution/Type", b"UNEXPECTED");
    assert!(!msg_validate());
}

#[test]
fn versioned_sese023_supported() {
    reset();
    msg_create("sese.023.001.09");
    populate_sese023_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_sese025_supported() {
    reset();
    msg_create("sese.025.001.08");
    populate_sese025_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_colr007_is_not_supported() {
    reset();
    msg_create("colr.007.001.08");
    populate_colr012_minimal();
    assert!(!msg_validate());
}

#[test]
fn versioned_colr012_supported() {
    reset();
    msg_create("colr.012.001.05");
    populate_colr012_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_pain002_supported() {
    reset();
    msg_create("pain.002.001.12");
    populate_pain002_minimal();
    assert!(msg_validate());
}

#[test]
fn msg_sign_and_verify_roundtrip() {
    reset();
    msg_parse("pacs.008", b"field=value").unwrap();
    let sk_bytes = [7u8; 32];
    let sig = msg_sign(&sk_bytes);
    let pk = SigningKey::from_bytes(&sk_bytes).verifying_key();
    assert!(msg_verify_sig(&sig, pk.as_bytes()));
}

#[test]
fn msg_sign_and_verify_roundtrip_dilithium() {
    use pqcrypto_mldsa::mldsa65 as dilithium;
    use pqcrypto_traits::sign::{PublicKey, SecretKey};
    reset();
    msg_parse("pacs.008", b"field=value").unwrap();
    let (pk, sk) = dilithium::keypair();
    let mut tagged = Vec::with_capacity(1 + sk.as_bytes().len());
    tagged.push(Algorithm::MlDsa as u8);
    tagged.extend_from_slice(sk.as_bytes());
    let sig = msg_sign(&tagged);
    assert!(msg_verify_sig(&sig, pk.as_bytes()));
}

#[test]
fn msg_sign_and_verify_roundtrip_secp256k1() {
    use k256::ecdsa::{SigningKey, VerifyingKey};
    reset();
    msg_parse("pacs.008", b"field=value").unwrap();
    let sk = SigningKey::from_bytes(&[9u8; 32].into()).expect("sk");
    let sk_bytes = sk.to_bytes();
    let mut tagged = Vec::with_capacity(1 + sk_bytes.len());
    tagged.push(Algorithm::Secp256k1 as u8);
    tagged.extend_from_slice(sk_bytes.as_slice());
    let sig = msg_sign(&tagged);
    let pk = VerifyingKey::from(&sk);
    let pk_bytes = pk.to_encoded_point(true);
    assert!(msg_verify_sig(&sig, pk_bytes.as_bytes()));
}

#[test]
fn msg_parse_xml_roundtrip() {
    reset();
    msg_parse(
            "pacs.008",
            b"<ISO20022 message=\"pacs.008\"><Field path=\"MsgId\">1</Field><Field path=\"IntrBkSttlmCcy\">USD</Field><Field path=\"IntrBkSttlmAmt\">10</Field><Field path=\"IntrBkSttlmDt\">2024-01-01</Field><Field path=\"DbtrAcct\">GB82WEST12345698765432</Field><Field path=\"CdtrAcct\">GB33BUKB20201555555555</Field><Field path=\"DbtrAgt\">DEUTDEFF</Field><Field path=\"CdtrAgt\">DEUTDEFF</Field></ISO20022>"
        ).unwrap();
    assert!(msg_validate());
    let xml = msg_serialize("XML").unwrap();
    let xml_str = String::from_utf8(xml).unwrap();
    assert!(xml_str.contains("<ISO20022"));
    assert!(xml_str.contains("CdtrAgt"));
}

#[test]
fn msg_parse_xml_wrapper_accepts_single_quoted_attributes() {
    reset();
    msg_parse(
        "pacs.008",
        b"<ISO20022 message='pacs.008'><Field path='MsgId'>1</Field></ISO20022>",
    )
    .expect("single-quoted internal XML wrapper attributes are well-formed");

    assert_eq!(msg_get("MsgId").as_deref(), Some(b"1".as_slice()));
}

#[test]
fn msg_parse_xml_wrapper_rejects_malformed_attribute_and_tag_shapes() {
    let cases: &[(&str, &[u8])] = &[
            (
                "message attribute substring",
                br#"<ISO20022 xmessage="pacs.008"><Field path="MsgId">1</Field></ISO20022>"#,
            ),
            (
                "path attribute substring",
                br#"<ISO20022 message="pacs.008"><Field xpath="MsgId">1</Field></ISO20022>"#,
            ),
            (
                "unknown root attribute",
                br#"<ISO20022 message="pacs.008" extra="x"><Field path="MsgId">1</Field></ISO20022>"#,
            ),
            (
                "unknown field attribute",
                br#"<ISO20022 message="pacs.008"><Field path="MsgId" extra="x">1</Field></ISO20022>"#,
            ),
            (
                "unsupported field encoding",
                br#"<ISO20022 message="pacs.008"><Field path="MsgId" encoding="hex">31</Field></ISO20022>"#,
            ),
            (
                "field element prefix match",
                br#"<ISO20022 message="pacs.008"><Fieldx path="MsgId">1</Field></ISO20022>"#,
            ),
            (
                "leading non-root markup",
                br#"<Ignored/><ISO20022 message="pacs.008"></ISO20022>"#,
            ),
            (
                "trailing non-root markup",
                br#"<ISO20022 message="pacs.008"></ISO20022><Ignored/>"#,
            ),
            (
                "entity-decoded invalid field path",
                br#"<ISO20022 message="pacs.008"><Field path="Msg&lt;Id">1</Field></ISO20022>"#,
            ),
            (
                "empty field index",
                br#"<ISO20022 message="pacs.008"><Field path="TxInf[]">1</Field></ISO20022>"#,
            ),
            (
                "self-closing field",
                br#"<ISO20022 message="pacs.008"><Field path="MsgId"/></ISO20022>"#,
            ),
            (
                "raw nested field markup",
                br#"<ISO20022 message="pacs.008"><Field path="MsgId"><b>1</b></Field></ISO20022>"#,
            ),
        ];

    for (label, xml) in cases {
        reset();
        let err = match msg_parse("pacs.008", xml) {
            Ok(()) => panic!("{label} must fail internal XML wrapper parsing"),
            Err(err) => err,
        };
        assert!(
            matches!(err, MsgError::InvalidFormat),
            "{label} returned {err:?}"
        );
        assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
    }
}
