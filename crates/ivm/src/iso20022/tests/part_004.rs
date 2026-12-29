#[test]
fn msg_serialize_xml_base64_encodes_utf8_that_is_not_xml_text() {
    reset();
    let msg_id = "bad-\u{1}-xml";
    msg_create("pacs.008");
    msg_set("MsgId", msg_id.as_bytes());

    let xml = msg_serialize("XML").expect("XML serializes");
    let xml_str = String::from_utf8(xml.clone()).expect("internal XML is UTF-8");
    assert!(xml_str.contains(r#"<Field path="MsgId" encoding="base64">"#));
    assert!(!xml_str.contains(msg_id));

    reset();
    msg_parse("pacs.008", &xml).expect("base64 internal XML parses");
    assert_eq!(msg_get("MsgId").as_deref(), Some(msg_id.as_bytes()));
}

#[test]
fn signature_blocks_marked_as_ignored() {
    reset();
    let xml = r#"
            <Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">
                <FIToFICstmrCdtTrf>
                    <GrpHdr>
                        <MsgId>sig-001</MsgId>
                    </GrpHdr>
                    <CdtTrfTxInf>
                        <IntrBkSttlmAmt Ccy="USD">10</IntrBkSttlmAmt>
                        <IntrBkSttlmDt>2024-01-01</IntrBkSttlmDt>
                        <DbtrAcct>
                            <Id><IBAN>GB82WEST12345698765432</IBAN></Id>
                        </DbtrAcct>
                        <CdtrAcct>
                            <Id><IBAN>GB33BUKB20201555555555</IBAN></Id>
                        </CdtrAcct>
                        <DbtrAgt>
                            <FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId>
                        </DbtrAgt>
                        <CdtrAgt>
                            <FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId>
                        </CdtrAgt>
                    </CdtTrfTxInf>
                    <Sgntr>
                        <SignedInfo>
                            <SignatureMethod>dummy</SignatureMethod>
                        </SignedInfo>
                        <SignatureValue>Zm9vYmFy</SignatureValue>
                    </Sgntr>
                </FIToFICstmrCdtTrf>
            </Document>
        "#;
    msg_parse("pacs.008", xml.as_bytes()).expect("parse pacs.008 with signature");
    assert_eq!(
        msg_get("Document/FIToFICstmrCdtTrf/Sgntr/@ignored").as_deref(),
        Some(SIGNATURE_IGNORED_VALUE),
    );
    assert!(msg_get("Document/FIToFICstmrCdtTrf/Sgntr/SignatureValue").is_none());
    assert!(msg_validate());
}

#[test]
fn amount_encode_decode_roundtrip() {
    let enc = encode_amount(42);
    assert_eq!(enc, b"42".to_vec());
    assert_eq!(decode_amount(&enc), Some(42));
    assert!(decode_amount(b"12a").is_none());
}

#[test]
fn validate_format_dispatches() {
    assert!(validate_format("IBAN", b"GB82WEST12345698765432"));
    assert!(!validate_format("IBAN", b"GB82WEST12345698765433"));
    assert!(!validate_format("IBAN", b"NO938601111794"));
    assert!(validate_format("BIC", b"DEUTDEFF"));
    assert!(validate_format("NUMERIC", b"12345"));
    assert!(!validate_format("NUMERIC", b"12a"));
}

#[test]
fn base64_encode_decode_roundtrip() {
    let data = b"hello world";
    let enc = encode_base64(data);
    assert_eq!(enc, b"aGVsbG8gd29ybGQ=".to_vec());
    assert_eq!(decode_base64(&enc), Some(data.to_vec()));
}

#[test]
fn decode_base64_rejects_invalid() {
    assert!(decode_base64(b"@@@=").is_none());
}

#[test]
fn decode_base64_into_reuses_buffer() {
    let mut out = Vec::new();
    decode_base64_into(b"SGVsbG8=", &mut out).unwrap();
    assert_eq!(out, b"Hello");
}

#[test]
fn decode_base64_into_rejects_invalid() {
    let mut out = Vec::new();
    assert!(decode_base64_into(b"@@@=", &mut out).is_none());
}
