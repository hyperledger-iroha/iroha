#[test]
fn msg_validate_none() {
    reset();
    assert!(!msg_validate());
}

#[test]
fn versioned_pacs008_supported() {
    reset();
    msg_create("pacs.008.001.10");
    populate_pacs008_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_pacs002_supported() {
    reset();
    msg_create("pacs.002.001.12");
    msg_set("OrgnlMsgId", b"ABC");
    msg_set("TxSts", b"ACSP");
    assert!(msg_validate());
}

#[test]
fn versioned_camt053_supported() {
    reset();
    msg_create("camt.053.001.08");
    populate_camt053_minimal();
    assert!(msg_validate());
}

#[test]
fn versioned_camt054_supported() {
    reset();
    msg_create("camt.054.001.08");
    msg_set("Ntfctn/Id", b"NTF1");
    msg_set("Ntfctn/Acct/Id", b"GB82WEST12345698765432");
    msg_add("Ntfctn/Ntry");
    msg_set("Ntfctn/Ntry[0]/Amt", b"15.00");
    msg_set("Ntfctn/Ntry[0]/Ccy", b"USD");
    msg_set("Ntfctn/Ntry[0]/CdtDbtInd", b"CRDT");
    assert!(msg_validate());
}

#[test]
fn versioned_camt052_supported() {
    reset();
    msg_create("camt.052.001.09");
    populate_camt052_minimal();
    assert!(msg_validate());
}

#[test]
fn parse_sample_pacs008() {
    assert_validated("pacs.008.001.08", SAMPLE_PACS008_XML);
    let msg_id = msg_get("MsgId");
    assert_eq!(msg_id.as_deref(), Some(b"ISO-008-GRP".as_ref()));
    assert_eq!(msg_get("IntrBkSttlmCcy").as_deref(), Some(b"USD".as_ref()));
    assert_eq!(
        msg_get("IntrBkSttlmAmt").as_deref(),
        Some(b"1400.00".as_ref())
    );
}

#[test]
fn iso_xsd_document_roots_cover_supported_xml_families() {
    for (message_type, root) in [
        ("colr.012.001.05", "CollSbstitnConf"),
        ("pacs.002.001.10", "FIToFIPmtStsRpt"),
        ("pacs.004.001.09", "PmtRtr"),
        ("pacs.007.001.09", "FIToFIPmtRvsl"),
        ("pacs.008.001.08", "FIToFICstmrCdtTrf"),
        ("pacs.009.001.10", "FICdtTrf"),
        ("pacs.028.001.09", "FIToFIPmtStsReq"),
        ("pacs.029.001.09", "RsltnOfInvstgtn"),
        ("pain.001.001.11", "CstmrCdtTrfInitn"),
        ("pain.002.001.12", "CstmrPmtStsRpt"),
        ("camt.029.001.09", "RsltnOfInvstgtn"),
        ("camt.052.001.08", "BkToCstmrAcctRpt"),
        ("camt.053.001.08", "BkToCstmrStmt"),
        ("camt.054.001.08", "BkToCstmrDbtCdtNtfctn"),
        ("camt.056.001.08", "FIToFIPmtCxlReq"),
        ("sese.023.001.11", "SctiesSttlmTxInstr"),
        ("sese.024.001.10", "SctiesSttlmTxStsAdvc"),
        ("sese.025.001.10", "SctiesSttlmTxConf"),
    ] {
        assert_eq!(
            document_root_matches_message(message_type, root),
            Some(true)
        );
        assert_eq!(
            document_root_matches_message(message_type, "WrongDocumentRoot"),
            Some(false)
        );
    }
}

#[test]
fn parse_real_iso20022_rejects_mismatched_xsd_document_root() {
    reset();
    let xml = r#"
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">
  <FIToFICstmrCdtTrf>
<GrpHdr><MsgId>WRONG-ROOT</MsgId></GrpHdr>
  </FIToFICstmrCdtTrf>
</Document>
"#;
    let err = parse_message("pacs.002.001.10", xml.as_bytes())
        .expect_err("pacs.002 must not accept pacs.008 document root");
    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_missing_xsd_document_root() {
    reset();
    let xml = r#"
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">
</Document>
"#;
    let err = parse_message("pacs.002.001.10", xml.as_bytes())
        .expect_err("real pacs.002 XML must carry its XSD document root");
    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_requested_version_drift() {
    reset();
    let err = parse_message("pacs.008.001.10", SAMPLE_PACS008_XML.as_bytes())
        .expect_err("exact requested MDR version must match payload declarations");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_header_document_definition_drift() {
    reset();
    let xml = SAMPLE_PACS008_XML.replace(
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08",
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.10",
    );
    let err = parse_message("pacs.008", xml.as_bytes())
        .expect_err("BAH MsgDefIdr must match Document XSD namespace exactly");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_spoofed_document_namespace_suffix() {
    reset();
    let xml = SAMPLE_PACS008_XML.replace(
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08",
        "https://attacker.invalid/schema:pacs.008.001.08",
    );
    let err = parse_message("pacs.008", xml.as_bytes())
        .expect_err("Document namespace must use the exact ISO 20022 XSD prefix");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_empty_document_namespace_definition() {
    reset();
    let xml = SAMPLE_PACS008_XML.replace(
        "urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08",
        "urn:iso:std:iso:20022:tech:xsd:",
    );
    let err = parse_message("pacs.008", xml.as_bytes())
        .expect_err("Document namespace must include a concrete message definition");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unqualified_document_namespace() {
    reset();
    let xml = SAMPLE_PACS008_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">"#,
        "<Document>",
    );
    let err = parse_message("pacs.008", xml.as_bytes())
        .expect_err("Document must be bound to the ISO 20022 XSD namespace");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_accepts_prefixed_iso_document_namespace() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML
        .replace(
            r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
            r#"<pacs:Document xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        )
        .replace("<FIToFIPmtStsRpt>", "<pacs:FIToFIPmtStsRpt>")
        .replace("</FIToFIPmtStsRpt>", "</pacs:FIToFIPmtStsRpt>")
        .replace("</Document>", "</pacs:Document>");
    let parsed = parse_message("pacs.002", xml.as_bytes())
        .expect("prefixed Document and payload root should resolve to ISO namespace");

    assert_eq!(parsed.message_type(), "pacs.002");
    assert_eq!(parsed.field_text("MsgId"), Some("ISO-PACS002-STATUS"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_prefixed_document_namespace_spoofing() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML
        .replace(
            r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
            r#"<pacs:Document xmlns:pacs="https://attacker.invalid/schema:pacs.002.001.10">"#,
        )
        .replace("<FIToFIPmtStsRpt>", "<pacs:FIToFIPmtStsRpt>")
        .replace("</FIToFIPmtStsRpt>", "</pacs:FIToFIPmtStsRpt>")
        .replace("</Document>", "</pacs:Document>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("prefixed Document namespace must use the ISO XSD URI");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_payload_root_namespace_spoofing() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML
        .replace(
            "<FIToFIPmtStsRpt>",
            r#"<evil:FIToFIPmtStsRpt xmlns:evil="https://attacker.invalid/schema:pacs.002.001.10">"#,
        )
        .replace("</FIToFIPmtStsRpt>", "</evil:FIToFIPmtStsRpt>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("Document payload root must resolve to the ISO XSD namespace");

    assert!(matches!(err, MsgError::UnknownMessageType));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_mismatched_closing_tag() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("</GrpHdr>", "</WrongGrpHdr>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("mismatched closing tags must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_extra_closing_tag() {
    reset();
    let xml = format!("{SAMPLE_PACS002_STATUS_XML}</Document>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("extra closing tags must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_attributed_closing_tag() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("</GrpHdr>", r#"</GrpHdr attr="x">"#);
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("closing tags with attributes must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unclosed_document_tag() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("</Document>", "");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unclosed Document tags must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_accepts_single_quoted_namespace_attribute() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<Document xmlns='urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10'>"#,
    );
    let parsed = parse_message("pacs.002", xml.as_bytes())
        .expect("single-quoted XML attributes are well-formed");

    assert_eq!(parsed.message_type(), "pacs.002");
    assert_eq!(parsed.field_text("MsgId"), Some("ISO-PACS002-STATUS"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unquoted_namespace_attribute() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<Document xmlns=urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10>"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unquoted XML namespace attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unterminated_attribute_value() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10>"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unterminated XML attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_duplicate_namespace_attribute() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10" xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("duplicate XML attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_trailing_attribute() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10" malformed>"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("malformed trailing XML attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_decodes_xml_entities_in_text_and_attributes() {
    reset();
    let xml = SAMPLE_PACS008_XML
        .replace(
            "<BizMsgIdr>ISO-SAMPLE-008</BizMsgIdr>",
            "<BizMsgIdr>ISO&#45;SAMPLE&amp;008</BizMsgIdr>",
        )
        .replace(
            r#"<IntrBkSttlmAmt Ccy="USD">1400.00</IntrBkSttlmAmt>"#,
            r#"<IntrBkSttlmAmt Ccy="US&#68;">1400.00</IntrBkSttlmAmt>"#,
        );
    let parsed = parse_message("pacs.008", xml.as_bytes())
        .expect("valid XML character references should parse");

    assert_eq!(
        parsed.field_text("AppHdr/BizMsgIdr"),
        Some("ISO-SAMPLE&008")
    );
    assert_eq!(parsed.field_text("IntrBkSttlmCcy"), Some("USD"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unknown_xml_entity_reference() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        "<MsgId>ISO-PACS002-STATUS</MsgId>",
        "<MsgId>ISO-&xxe;-STATUS</MsgId>",
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unknown XML entities must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unterminated_xml_entity_reference() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        "<MsgId>ISO-PACS002-STATUS</MsgId>",
        "<MsgId>ISO&amp-PACS002-STATUS</MsgId>",
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unterminated XML entities must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_invalid_numeric_xml_character_reference() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<IntrBkSttlmAmt Ccy="USD">1400</IntrBkSttlmAmt>"#,
        r#"<IntrBkSttlmAmt Ccy="US&#x0;">1400</IntrBkSttlmAmt>"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("invalid XML numeric character references must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_raw_invalid_xml_character_in_text() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        "<MsgId>ISO-PACS002-STATUS</MsgId>",
        "<MsgId>ISO-\u{1}-STATUS</MsgId>",
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("raw invalid XML characters in text must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_raw_invalid_xml_character_in_attribute() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<IntrBkSttlmAmt Ccy="USD">1400</IntrBkSttlmAmt>"#,
        "<IntrBkSttlmAmt Ccy=\"US\u{1}\">1400</IntrBkSttlmAmt>",
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("raw invalid XML characters in attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_raw_less_than_in_attribute_value() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<IntrBkSttlmAmt Ccy="USD">1400</IntrBkSttlmAmt>"#,
        r#"<IntrBkSttlmAmt Ccy="US<D">1400</IntrBkSttlmAmt>"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("raw less-than characters in XML attributes must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_accepts_xml_declaration_and_well_formed_comment() {
    reset();
    let xml = format!("<?xml version=\"1.0\"?>\n<!--valid comment-->\n{SAMPLE_PACS002_STATUS_XML}");
    let parsed = parse_message("pacs.002", xml.as_bytes())
        .expect("well-formed XML declaration and comments should parse");

    assert_eq!(parsed.message_type(), "pacs.002");
    assert_eq!(parsed.field_text("MsgId"), Some("ISO-PACS002-STATUS"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_concatenates_text_split_by_comment() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        "<MsgId>ISO-PACS002-STATUS</MsgId>",
        "<MsgId>ISO-<!--valid-->PACS002-STATUS</MsgId>",
    );
    let parsed = parse_message("pacs.002", xml.as_bytes())
        .expect("comments inside simple content should not overwrite text chunks");

    assert_eq!(parsed.field_text("MsgId"), Some("ISO-PACS002-STATUS"));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_text_before_child_element() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("<GrpHdr>", "<GrpHdr>mixed");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("mixed content before child elements must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_text_after_child_element() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("</MsgId>", "</MsgId>mixed");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("mixed content after child elements must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_content_outside_single_root() {
    for (label, xml) in [
        (
            "extra leading root",
            format!("<Ignored/>{SAMPLE_PACS002_STATUS_XML}"),
        ),
        (
            "trailing text",
            format!("{SAMPLE_PACS002_STATUS_XML}outside"),
        ),
    ] {
        reset();
        let err = match parse_message("pacs.002", xml.as_bytes()) {
            Ok(_) => panic!("{label} outside the ISO XML root must fail parsing"),
            Err(err) => err,
        };

        assert!(matches!(err, MsgError::InvalidFormat), "{label}: {err:?}");
        assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
    }
}

#[test]
fn parse_real_iso20022_rejects_unterminated_comment() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace("<GrpHdr>", "<!--unterminated><GrpHdr>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unterminated comments must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_comment_body() {
    reset();
    let xml = format!("<!--bad--comment-->\n{SAMPLE_PACS002_STATUS_XML}");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("comments containing double hyphen must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_processing_instruction() {
    reset();
    let xml = format!("<?bad processing>\n{SAMPLE_PACS002_STATUS_XML}");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unterminated processing instructions must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unsupported_doctype_declaration() {
    reset();
    let xml = format!("<!DOCTYPE Document [<!ENTITY x \"boom\">]>\n{SAMPLE_PACS002_STATUS_XML}");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("DOCTYPE declarations must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_unsupported_cdata_section() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        "<MsgId>ISO-PACS002-STATUS</MsgId>",
        "<MsgId><![CDATA[ISO-PACS002-STATUS]]></MsgId>",
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("CDATA must fail real ISO XML parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_document_qname() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML
        .replace(
            r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
            r#"<pacs::Document xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        )
        .replace("</Document>", "</pacs::Document>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("malformed Document QNames must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_payload_root_qname() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML
        .replace(
            "<FIToFIPmtStsRpt>",
            r#"<pacs::FIToFIPmtStsRpt xmlns:pacs="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        )
        .replace("</FIToFIPmtStsRpt>", "</pacs::FIToFIPmtStsRpt>");
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("malformed payload root QNames must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_malformed_namespace_declaration_name() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<pacs:Document xmlns::pacs="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("malformed namespace declaration names must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_rejects_invalid_element_name_start() {
    reset();
    let xml = SAMPLE_PACS002_STATUS_XML.replace(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
        r#"<1Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.002.001.10">"#,
    );
    let err = parse_message("pacs.002", xml.as_bytes())
        .expect_err("unsupported XML element names must fail parsing");

    assert!(matches!(err, MsgError::InvalidFormat));
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_real_iso20022_allows_canonical_family_request_with_consistent_version() {
    reset();
    let parsed = parse_message("pacs.008", SAMPLE_PACS008_XML.as_bytes())
        .expect("canonical family requests defer exact MDR allowlists to profiles");

    assert_eq!(parsed.message_type(), "pacs.008");
    assert_eq!(
        parsed.field_text("AppHdr/MsgDefIdr"),
        Some("pacs.008.001.08")
    );
    assert!(super::MESSAGE_STACK.with(|stack| stack.borrow().is_empty()));
}

#[test]
fn parse_sample_pacs009() {
    assert_validated("pacs.009.001.10", SAMPLE_PACS009_XML);
    assert_eq!(
        msg_get("BizMsgIdr").as_deref(),
        Some(b"PACS009-BIZ".as_ref())
    );
    assert_eq!(
        msg_get("MsgDefIdr").as_deref(),
        Some(b"pacs.009.001.10".as_ref())
    );
    assert_eq!(msg_get("IntrBkSttlmAmt").as_deref(), Some(b"2500".as_ref()));
    assert_eq!(msg_get("IntrBkSttlmCcy").as_deref(), Some(b"USD".as_ref()));
    assert_eq!(
        msg_get("DbtrAcct").as_deref(),
        Some(b"GB82WEST12345698765432".as_ref())
    );
    assert_eq!(
        msg_get("CdtrAcct").as_deref(),
        Some(b"GB33BUKB20201555555555".as_ref())
    );
    assert_eq!(msg_get("Purp").as_deref(), Some(b"SECU".as_ref()));
}
