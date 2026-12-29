#[derive(Clone, Copy)]
enum TestOcspResponseStatus {
    Good,
    Revoked,
}

struct GeneratedOcspSignedPayload {
    payload: String,
    trust_anchor_pin: String,
    response_der_base64: String,
}

fn signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
    response_status: TestOcspResponseStatus,
    embed_ocsp_response: bool,
    signing_time: &str,
) -> GeneratedOcspSignedPayload {
    for _ in 0..128 {
        if let Some(payload) = try_signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
            response_status,
            embed_ocsp_response,
            signing_time,
        ) {
            return payload;
        }
    }
    panic!("generated OCSP X.509 fixture must satisfy low-S certificate signature policy")
}

fn try_signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
    response_status: TestOcspResponseStatus,
    embed_ocsp_response: bool,
    signing_time: &str,
) -> Option<GeneratedOcspSignedPayload> {
    let issuer_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut issuer_params =
        test_certificate_params("ocsp-issuer.example", "ISO Bridge Generated OCSP Issuer");
    issuer_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    issuer_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
    ];
    let issuer_cert = issuer_params.self_signed(&issuer_key).expect_value();
    let issuer = Issuer::new(issuer_params, issuer_key);

    let leaf_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut leaf_params =
        test_certificate_params("ocsp-leaf.example", "ISO Bridge Generated OCSP Leaf");
    leaf_params.is_ca = IsCa::NoCa;
    leaf_params
        .custom_extensions
        .push(critical_key_usage_digital_signature_extension());
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).expect_value();
    if !generated_x509_certificate_signatures_are_accepted(
        leaf_cert.der().as_ref(),
        issuer_cert.der().as_ref(),
        None,
    ) {
        return None;
    }

    let response_der = test_ocsp_response_der(
        leaf_cert.der().as_ref(),
        issuer_cert.der().as_ref(),
        issuer_cert.der().as_ref(),
        issuer.key(),
        response_status,
        None,
    );
    let response_der_base64 = BASE64_STANDARD.encode(&response_der);
    let extra_x509_data_xml = embed_ocsp_response
        .then(|| format!("<EncapsulatedOCSPValue>{response_der_base64}</EncapsulatedOCSPValue>"))
        .unwrap_or_default();
    let certificates_der = [leaf_cert.der().as_ref(), issuer_cert.der().as_ref()];
    let signed_payload = signed_pacs008_xml_with_certificate_chain_material_and_x509_extra(
        &leaf_key,
        &certificates_der,
        &extra_x509_data_xml,
        signing_time,
    );

    Some(GeneratedOcspSignedPayload {
        payload: signed_payload.payload,
        trust_anchor_pin: signed_payload.issuer_sha256,
        response_der_base64,
    })
}

fn signed_pacs008_xml_with_generated_delegated_ocsp_x509_certificate_chain(
    include_responder_certificate: bool,
) -> GeneratedOcspSignedPayload {
    for _ in 0..128 {
        if let Some(payload) =
            try_signed_pacs008_xml_with_generated_delegated_ocsp_x509_certificate_chain(
                include_responder_certificate,
            )
        {
            return payload;
        }
    }
    panic!("generated delegated OCSP X.509 fixture must satisfy low-S certificate signature policy")
}

fn try_signed_pacs008_xml_with_generated_delegated_ocsp_x509_certificate_chain(
    include_responder_certificate: bool,
) -> Option<GeneratedOcspSignedPayload> {
    let issuer_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut issuer_params =
        CertificateParams::new(vec!["delegated-ocsp-issuer.example".to_owned()]).expect_value();
    issuer_params.distinguished_name.push(
        DnType::CommonName,
        "ISO Bridge Generated Delegated OCSP Issuer",
    );
    issuer_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    issuer_params
        .custom_extensions
        .push(critical_key_usage_digital_signature_key_cert_sign_extension());
    let issuer_cert = issuer_params.self_signed(&issuer_key).expect_value();
    let issuer = Issuer::new(issuer_params, issuer_key);

    let leaf_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut leaf_params =
        CertificateParams::new(vec!["delegated-ocsp-leaf.example".to_owned()]).expect_value();
    leaf_params.distinguished_name.push(
        DnType::CommonName,
        "ISO Bridge Generated Delegated OCSP Leaf",
    );
    leaf_params.is_ca = IsCa::NoCa;
    leaf_params
        .custom_extensions
        .push(critical_key_usage_digital_signature_extension());
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).expect_value();

    let responder_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut responder_params =
        CertificateParams::new(vec!["delegated-ocsp-responder.example".to_owned()]).expect_value();
    responder_params.distinguished_name.push(
        DnType::CommonName,
        "ISO Bridge Generated Delegated OCSP Responder",
    );
    responder_params.is_ca = IsCa::NoCa;
    responder_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::OcspSigning];
    responder_params
        .custom_extensions
        .push(critical_key_usage_digital_signature_extension());
    let responder_cert = responder_params
        .signed_by(&responder_key, &issuer)
        .expect_value();
    if !generated_x509_certificate_signatures_are_accepted(
        leaf_cert.der().as_ref(),
        issuer_cert.der().as_ref(),
        Some(responder_cert.der().as_ref()),
    ) {
        return None;
    }

    let response_der = test_ocsp_response_der(
        leaf_cert.der().as_ref(),
        issuer_cert.der().as_ref(),
        responder_cert.der().as_ref(),
        &responder_key,
        TestOcspResponseStatus::Good,
        include_responder_certificate.then(|| responder_cert.der().as_ref()),
    );
    let response_der_base64 = BASE64_STANDARD.encode(&response_der);
    let certificates_der = [leaf_cert.der().as_ref(), issuer_cert.der().as_ref()];
    let signed_payload = signed_pacs008_xml_with_certificate_chain_material_and_x509_extra(
        &leaf_key,
        &certificates_der,
        "",
        XML_SIGNATURE_TEST_SIGNING_TIME,
    );

    Some(GeneratedOcspSignedPayload {
        payload: signed_payload.payload,
        trust_anchor_pin: signed_payload.issuer_sha256,
        response_der_base64,
    })
}

fn generated_x509_certificate_signatures_are_accepted(
    leaf_der: &[u8],
    issuer_der: &[u8],
    responder_der: Option<&[u8]>,
) -> bool {
    let Ok(leaf) = parse_x509_certificate_der(leaf_der) else {
        return false;
    };
    let Ok(issuer) = parse_x509_certificate_der(issuer_der) else {
        return false;
    };
    if verify_x509_certificate_signature(&leaf, &issuer).is_err()
        || verify_x509_certificate_signature(&issuer, &issuer).is_err()
    {
        return false;
    }
    if let Some(responder_der) = responder_der {
        let Ok(responder) = parse_x509_certificate_der(responder_der) else {
            return false;
        };
        return verify_x509_certificate_signature(&responder, &issuer).is_ok();
    }
    true
}

fn test_ocsp_response_der(
    leaf_der: &[u8],
    issuer_der: &[u8],
    responder_der: &[u8],
    signer_key: &RcgenKeyPair,
    status: TestOcspResponseStatus,
    responder_certificate_der: Option<&[u8]>,
) -> Vec<u8> {
    let leaf = parse_x509_certificate_der(leaf_der).expect_value();
    let issuer = parse_x509_certificate_der(issuer_der).expect_value();
    let responder = parse_x509_certificate_der(responder_der).expect_value();

    let mut single_response = test_ocsp_cert_id_der(&leaf, &issuer);
    single_response.extend(test_ocsp_cert_status_der(status));
    single_response.extend(der_tlv(0x18, b"20260601141606Z".to_vec()));
    single_response.extend(der_tlv(0xA0, der_tlv(0x18, b"21260508141606Z".to_vec())));
    let single_response = der_sequence(single_response);

    let mut response_data = Vec::new();
    response_data.extend(der_tlv(0xA1, responder.subject().as_raw().to_vec()));
    response_data.extend(der_tlv(0x18, b"20260601141606Z".to_vec()));
    response_data.extend(der_sequence(single_response));
    let tbs_response_data = der_sequence(response_data);

    let signature = signer_key.sign(&tbs_response_data).expect_value();
    let signature = low_s_p256_signature_der_from_bytes(&signature);
    let mut signature_bits = vec![0];
    signature_bits.extend(signature);

    let mut basic_response = tbs_response_data.clone();
    basic_response.extend(der_sequence(der_tlv(
        0x06,
        OID_ECDSA_WITH_SHA256_DER.to_vec(),
    )));
    basic_response.extend(der_tlv(0x03, signature_bits));
    if let Some(certificate_der) = responder_certificate_der {
        basic_response.extend(der_tlv(0xA0, der_sequence(certificate_der.to_vec())));
    }
    let basic_response = der_sequence(basic_response);

    let mut response_bytes = Vec::new();
    response_bytes.extend(der_tlv(0x06, OID_OCSP_BASIC_RESPONSE_DER.to_vec()));
    response_bytes.extend(der_tlv(0x04, basic_response));
    let response_bytes = der_sequence(response_bytes);

    let mut ocsp_response = Vec::new();
    ocsp_response.extend(der_tlv(0x0A, vec![0]));
    ocsp_response.extend(der_tlv(0xA0, response_bytes));
    der_sequence(ocsp_response)
}

fn test_ocsp_cert_id_der(leaf: &X509Certificate<'_>, issuer: &X509Certificate<'_>) -> Vec<u8> {
    let issuer_name_hash = Sha256::digest(issuer.subject().as_raw());
    let issuer_key_hash = Sha256::digest(issuer.public_key().subject_public_key.data.as_ref());
    let mut cert_id = Vec::new();
    cert_id.extend(der_sequence(der_tlv(0x06, OID_SHA256_DER.to_vec())));
    cert_id.extend(der_tlv(0x04, issuer_name_hash.to_vec()));
    cert_id.extend(der_tlv(0x04, issuer_key_hash.to_vec()));
    cert_id.extend(der_tlv(0x02, leaf.raw_serial().to_vec()));
    der_sequence(cert_id)
}

fn test_ocsp_cert_status_der(status: TestOcspResponseStatus) -> Vec<u8> {
    match status {
        TestOcspResponseStatus::Good => der_tlv(0x80, Vec::new()),
        TestOcspResponseStatus::Revoked => {
            der_tlv(0xA1, der_tlv(0x18, b"20260601000000Z".to_vec()))
        }
    }
}

fn swift_pacs008_xml(business_message_id: &str, uetr: &str) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:pacs.008.001.08">
<FIToFICstmrCdtTrf>
  <GrpHdr><MsgId>{business_message_id}-grp</MsgId></GrpHdr>
  <CdtTrfTxInf>
    <PmtId><UETR>{uetr}</UETR></PmtId>
    <IntrBkSttlmAmt Ccy="USD">10.00</IntrBkSttlmAmt>
    <IntrBkSttlmDt>2024-01-01</IntrBkSttlmDt>
    <DbtrAcct><Id><IBAN>GB82WEST12345698765432</IBAN></Id></DbtrAcct>
    <CdtrAcct><Id><IBAN>GB82WEST12345698765432</IBAN></Id></CdtrAcct>
    <DbtrAgt><FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId></DbtrAgt>
    <CdtrAgt><FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId></CdtrAgt>
  </CdtTrfTxInf>
</FIToFICstmrCdtTrf>
  </Document>"#
    );
    data_pdu_with_app_header(
        business_message_id,
        "pacs.008.001.08",
        "swift.cbprplus.02",
        &document,
    )
}

fn live_pacs008_xml(
    business_message_id: &str,
    msg_def_id: &str,
    business_service: &str,
    currency: &str,
    amount: &str,
    uetr: &str,
) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:{msg_def_id}">
<FIToFICstmrCdtTrf>
  <GrpHdr><MsgId>{business_message_id}-grp</MsgId></GrpHdr>
  <CdtTrfTxInf>
    <PmtId><UETR>{uetr}</UETR></PmtId>
    <IntrBkSttlmAmt Ccy="{currency}">{amount}</IntrBkSttlmAmt>
    <IntrBkSttlmDt>2024-01-01</IntrBkSttlmDt>
    <DbtrAcct><Id><IBAN>GB82WEST12345698765432</IBAN></Id></DbtrAcct>
    <CdtrAcct><Id><IBAN>GB82WEST12345698765432</IBAN></Id></CdtrAcct>
    <DbtrAgt><FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId></DbtrAgt>
    <CdtrAgt><FinInstnId><BICFI>MARKDEFF</BICFI></FinInstnId></CdtrAgt>
  </CdtTrfTxInf>
</FIToFICstmrCdtTrf>
  </Document>"#
    );
    data_pdu_with_app_header(business_message_id, msg_def_id, business_service, &document)
}

fn fedwire_pacs008_xml(business_message_id: &str, uetr: &str) -> String {
    live_pacs008_xml(
        business_message_id,
        "pacs.008.001.08",
        "fedwire.funds.01",
        "USD",
        "10.00",
        uetr,
    )
}

fn swift_live_pacs008_xml(business_message_id: &str, uetr: &str) -> String {
    live_pacs008_xml(
        business_message_id,
        "pacs.008.001.08",
        "swift.cbprplus.02",
        "USD",
        "10.00",
        uetr,
    )
}

fn live_pacs002_xml(business_message_id: &str, msg_def_id: &str, business_service: &str) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:{msg_def_id}">
<FIToFIPmtStsRpt>
  <GrpHdr>
    <MsgId>{business_message_id}-grp</MsgId>
    <CreDtTm>2025-01-01T12:01:00Z</CreDtTm>
  </GrpHdr>
  <OrgnlGrpInfAndSts>
    <OrgnlMsgId>{business_message_id}-orig</OrgnlMsgId>
    <OrgnlMsgNmId>pacs.008.001.08</OrgnlMsgNmId>
    <GrpSts>ACSP</GrpSts>
  </OrgnlGrpInfAndSts>
  <TxInfAndSts>
    <StsId>{business_message_id}-tx</StsId>
    <TxSts>ACSP</TxSts>
    <AddtlInf>live profile status fixture</AddtlInf>
  </TxInfAndSts>
</FIToFIPmtStsRpt>
  </Document>"#
    );
    data_pdu_with_app_header(business_message_id, msg_def_id, business_service, &document)
}

fn live_pacs004_xml(business_message_id: &str, msg_def_id: &str, business_service: &str) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:{msg_def_id}">
<PmtRtr>
  <GrpHdr>
    <MsgId>{business_message_id}-grp</MsgId>
    <CreDtTm>2025-01-01T12:02:00Z</CreDtTm>
  </GrpHdr>
  <OrgnlGrpInf>
    <OrgnlMsgId>{business_message_id}-orig</OrgnlMsgId>
  </OrgnlGrpInf>
  <TxInf>
    <OrgnlInstrId>{business_message_id}-instr</OrgnlInstrId>
    <RtrdIntrBkSttlmAmt Ccy="USD">10.00</RtrdIntrBkSttlmAmt>
    <ChrgBr>SHAR</ChrgBr>
    <RtrRsnInf><Rsn><Cd>AC01</Cd></Rsn></RtrRsnInf>
  </TxInf>
</PmtRtr>
  </Document>"#
    );
    data_pdu_with_app_header(business_message_id, msg_def_id, business_service, &document)
}

fn live_camt056_xml(business_message_id: &str, msg_def_id: &str, business_service: &str) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:{msg_def_id}">
<FIToFIPmtCxlReq>
  <Assgnmt>
    <Id>{business_message_id}-assignment</Id>
    <CreDtTm>2025-01-01T12:03:00Z</CreDtTm>
  </Assgnmt>
  <Undrlyg>
    <TxInf>
      <OrgnlGrpInf>
        <OrgnlMsgId>{business_message_id}-orig</OrgnlMsgId>
        <OrgnlMsgNmId>pacs.008.001.08</OrgnlMsgNmId>
      </OrgnlGrpInf>
      <OrgnlInstrId>{business_message_id}-instr</OrgnlInstrId>
      <OrgnlEndToEndId>{business_message_id}-e2e</OrgnlEndToEndId>
      <OrgnlTxId>{business_message_id}-tx</OrgnlTxId>
      <CxlRsnInf>
        <Rsn><Cd>DUPL</Cd></Rsn>
        <AddtlInf>live profile cancellation fixture</AddtlInf>
      </CxlRsnInf>
    </TxInf>
  </Undrlyg>
</FIToFIPmtCxlReq>
  </Document>"#
    );
    data_pdu_with_app_header(business_message_id, msg_def_id, business_service, &document)
}

fn xsd_tag_with_attr<'a>(
    xsd: &'a str,
    tag_name: &str,
    attr_name: &str,
    expected_value: &str,
) -> Option<&'a str> {
    let pattern = format!("<{tag_name}");
    let mut rest = xsd;
    while let Some(offset) = rest.find(&pattern) {
        let candidate = &rest[offset..];
        let end = candidate.find('>')?;
        let tag = &candidate[..=end];
        if attr_value(tag, attr_name).as_deref() == Some(expected_value) {
            return Some(tag);
        }
        rest = candidate.get(end + 1..)?;
    }
    None
}

fn xsd_schema_target_namespace(xsd: &str) -> Option<String> {
    let schema_start = xsd.find("<xs:schema")?;
    let schema = &xsd[schema_start..];
    let schema_end = schema.find('>')?;
    attr_value(&schema[..=schema_end], "targetNamespace")
}

fn xsd_document_payload_root(xsd: &str) -> Option<String> {
    let document_tag = xsd_tag_with_attr(xsd, "xs:element", "name", "Document")?;
    let document_type = attr_value(document_tag, "type")?;
    let document_type_tag = xsd_tag_with_attr(xsd, "xs:complexType", "name", &document_type)?;
    let document_type_start = xsd.find(document_type_tag)?;
    let document_type_body = &xsd[document_type_start + document_type_tag.len()..];
    let sequence_start = document_type_body.find("<xs:sequence")?;
    let sequence = &document_type_body[sequence_start..];
    let element_start = sequence.find("<xs:element")?;
    let element = &sequence[element_start..];
    let element_end = element.find('>')?;
    attr_value(&element[..=element_end], "name")
}

fn live_pacs009_xml(business_message_id: &str, msg_def_id: &str, business_service: &str) -> String {
    let document = format!(
        r#"  <Document xmlns="urn:iso:std:iso:20022:tech:xsd:{msg_def_id}">
<FICdtTrf>
  <GrpHdr>
    <MsgId>{business_message_id}-grp</MsgId>
    <InstgAgt><FinInstnId><BICFI>DEUTDEFF</BICFI></FinInstnId></InstgAgt>
    <InstdAgt><FinInstnId><BICFI>MARKDEFF</BICFI></FinInstnId></InstdAgt>
  </GrpHdr>
  <CdtTrfTxInf>
    <IntrBkSttlmAmt Ccy="USD">2500.00</IntrBkSttlmAmt>
    <IntrBkSttlmDt>2024-01-03</IntrBkSttlmDt>
    <DbtrAcct><Id><IBAN>GB82WEST12345698765432</IBAN></Id></DbtrAcct>
    <CdtrAcct><Id><IBAN>GB33BUKB20201555555555</IBAN></Id></CdtrAcct>
    <Purp><Cd>SECU</Cd></Purp>
  </CdtTrfTxInf>
</FICdtTrf>
  </Document>"#
    );
    data_pdu_with_app_header(business_message_id, msg_def_id, business_service, &document)
}

fn remove_xml_element(payload: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = payload
        .find(&open)
        .unwrap_or_else(|| panic!("fixture must contain <{tag}>"));
    let close_start = payload[start..]
        .find(&close)
        .map(|offset| start + offset)
        .unwrap_or_else(|| panic!("fixture must contain </{tag}>"));
    let end = close_start + close.len();
    let mut stripped = payload.to_owned();
    stripped.replace_range(start..end, "");
    stripped
}

fn data_pdu_with_app_header(
    business_message_id: &str,
    msg_def_id: &str,
    business_service: &str,
    document: &str,
) -> String {
    format!(
        r#"<DataPDU>
  <AppHdr xmlns="urn:iso:std:iso:20022:tech:xsd:head.001.001.01">
<BizMsgIdr>{business_message_id}</BizMsgIdr>
<MsgDefIdr>{msg_def_id}</MsgDefIdr>
<BizSvc>{business_service}</BizSvc>
<CreDt>2025-01-01T12:00:00Z</CreDt>
  </AppHdr>
{document}
</DataPDU>"#
    )
}

fn sample_config_with_live_reference_data() -> (actual::IsoBridge, Vec<NamedTempFile>) {
    let asset_definition_id = sample_asset_definition_literal();
    let bic_lei = write_snapshot(
        r#"{
            "version":"2024-05-01",
            "source":"GLEIF sample",
            "entries":[
                {"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"},
                {"bic":"MARKDEFF","lei":"5493001KJTIIGC8Y1R12"}
            ]
        }"#,
    );
    let isin_crosswalk = write_snapshot(&format!(
        r#"{{
            "version":"2024-05-01",
            "source":"ANNA DSB sample",
            "entries":[{{
                "isin":"US0378331005",
                "cusip":"037833100",
                "asset_definition_id":"{asset_definition_id}"
            }}]
        }}"#
    ));
    let mic_directory = write_snapshot(
        r#"{
            "version":"2024-05-01",
            "source":"ISO 10383 sample",
            "entries":[{"mic":"XNAS","status":"ACTIVE"}]
        }"#,
    );
    let csd_venue = write_snapshot(
        r#"{
            "version":"2024-05-01",
            "source":"CSD sample",
            "entries":[{"mic":"XNAS","csd_id":"DTC","ledger_domain_id":"securities"}]
        }"#,
    );
    let securities_account = write_snapshot(&format!(
        r#"{{
            "version":"2024-05-01",
            "source":"CSD account sample",
            "entries":[
                {{
                    "settlement_account":"DLVRY-ACC",
                    "bic":"DEUTDEFF",
                    "account_id":"{}"
                }},
                {{
                    "settlement_account":"RCVG-ACC",
                    "bic":"MARKDEFF",
                    "account_id":"{}"
                }}
            ]
        }}"#,
        sample_account_bundle().1,
        sample_account_bundle().1
    ));
    let cash_leg = write_snapshot(&format!(
        r#"{{
            "version":"2024-05-01",
            "source":"CSD cash-leg sample",
            "entries":[{{
                "currency":"USD",
                "payment_type":"APMT",
                "asset_definition_id":"{asset_definition_id}"
            }}]
        }}"#
    ));
    let mut config = sample_config();
    config.reference_data.bic_lei_path = Some(bic_lei.path().to_path_buf());
    config.reference_data.isin_crosswalk_path = Some(isin_crosswalk.path().to_path_buf());
    config.reference_data.mic_directory_path = Some(mic_directory.path().to_path_buf());
    config.reference_data.csd_venue_path = Some(csd_venue.path().to_path_buf());
    config.reference_data.securities_account_path = Some(securities_account.path().to_path_buf());
    config.reference_data.cash_leg_path = Some(cash_leg.path().to_path_buf());
    (
        config,
        vec![
            bic_lei,
            isin_crosswalk,
            mic_directory,
            csd_venue,
            securities_account,
            cash_leg,
        ],
    )
}

fn test_metadata(
    message_type: &str,
    business_message_id: Option<String>,
    uetr: Option<String>,
    payload_hash: String,
) -> IsoMessageMetadata {
    IsoMessageMetadata::inbound(
        "generic-iso20022",
        message_type,
        None,
        business_message_id,
        uetr,
        payload_hash,
        "snapshot".to_owned(),
        false,
    )
}

#[track_caller]
fn record_test_business_message(
    runtime: &Iso20022BridgeRuntime,
    message_id: &str,
    business_id: &str,
    payload_hash: &str,
) {
    assert!(runtime.check_and_record_inbound(
        message_id,
        test_metadata(
            "pacs.008",
            Some(business_id.to_owned()),
            None,
            payload_hash.to_owned(),
        ),
    ));
}

fn inbound_metadata(message_id: &str, message_type: &str) -> IsoMessageMetadata {
    test_metadata(
        message_type,
        Some(format!("{message_id}-biz")),
        None,
        format!("{message_id}-payload-hash"),
    )
}

fn record_original(runtime: &Iso20022BridgeRuntime, message_id: &str, message_type: &str) {
    assert!(
        runtime.check_and_record_inbound(message_id, inbound_metadata(message_id, message_type)),
        "record original {message_id}"
    );
}

#[track_caller]
fn assert_message_status_label(runtime: &Iso20022BridgeRuntime, message_id: &str, expected: &str) {
    assert_eq!(
        runtime
            .message_status(message_id)
            .expect_value()
            .status_label(),
        expected
    );
}

#[track_caller]
fn assert_message_pacs002_code(runtime: &Iso20022BridgeRuntime, message_id: &str, expected: &str) {
    assert_eq!(
        runtime
            .message_status(message_id)
            .expect_value()
            .pacs002_code(),
        expected
    );
}

fn apply_test_lifecycle(
    runtime: &Iso20022BridgeRuntime,
    message_type: &str,
    parsed: &ParsedMessage,
) -> (String, IsoLifecycleOutcome) {
    let lifecycle_id =
        Iso20022BridgeRuntime::lifecycle_message_id(message_type, parsed).expect_value();
    assert!(runtime.check_and_record_message(&lifecycle_id));
    let outcome = runtime
        .apply_inbound_lifecycle_message(&lifecycle_id, message_type, parsed)
        .expect_value();
    (lifecycle_id, outcome)
}

fn signed_pacs008_xml_with_certificate_chain_issuer_name_mismatch() -> CertificateChainSignedPayload
{
    signed_pacs008_xml_with_certificate_chain_options(
        true,
        true,
        true,
        CertificateChainValidity::Valid,
        CertificateChainIssuerName::MismatchedLeafIssuer,
        false,
    )
}

fn signed_pacs008_xml_with_leaf_ca_certificate_chain() -> CertificateChainSignedPayload {
    signed_pacs008_xml_with_certificate_chain_options(
        true,
        true,
        true,
        CertificateChainValidity::Valid,
        CertificateChainIssuerName::Matching,
        true,
    )
}

enum GeneratedCertificateChain {
    NoncriticalIssuerBasicConstraints,
    NoncriticalIssuerKeyUsage,
    P384Issuer,
    NoncriticalLeafKeyUsage,
    CriticalUnknown(CertificateChainCriticalUnknownExtension),
    CriticalUnsupported(CertificateChainCriticalUnsupportedParsedExtension),
}

fn signed_pacs008_xml_with_certificate_chain_noncritical_issuer_basic_constraints()
-> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::NoncriticalIssuerBasicConstraints)
}

fn signed_pacs008_xml_with_certificate_chain_noncritical_issuer_key_usage()
-> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::NoncriticalIssuerKeyUsage)
}

fn signed_pacs008_xml_with_p384_issuer_certificate_chain() -> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::P384Issuer)
}

fn signed_pacs008_xml_with_certificate_chain_noncritical_leaf_key_usage()
-> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::NoncriticalLeafKeyUsage)
}

fn signed_pacs008_xml_with_certificate_chain_critical_unknown_extension(
    target: CertificateChainCriticalUnknownExtension,
) -> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::CriticalUnknown(target))
}

fn signed_pacs008_xml_with_certificate_chain_critical_unsupported_parsed_extension(
    target: CertificateChainCriticalUnsupportedParsedExtension,
) -> CertificateChainSignedPayload {
    generated_certificate_chain(GeneratedCertificateChain::CriticalUnsupported(target))
}

fn generated_certificate_chain(
    variant: GeneratedCertificateChain,
) -> CertificateChainSignedPayload {
    let issuer_key = match &variant {
        GeneratedCertificateChain::P384Issuer => {
            RcgenKeyPair::generate_for(&PKCS_ECDSA_P384_SHA384)
        }
        _ => RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256),
    }
    .expect_value();
    let mut issuer_params = test_certificate_params("iso-issuer.example", "ISO Bridge Test Issuer");
    match &variant {
        GeneratedCertificateChain::NoncriticalIssuerBasicConstraints => {
            issuer_params.key_usages = vec![
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyCertSign,
            ];
            issuer_params
                .custom_extensions
                .push(noncritical_basic_constraints_ca_extension());
        }
        GeneratedCertificateChain::NoncriticalIssuerKeyUsage => {
            issuer_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            issuer_params
                .custom_extensions
                .push(noncritical_key_usage_digital_signature_key_cert_sign_extension());
        }
        _ => {
            issuer_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            issuer_params.key_usages = vec![
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyCertSign,
            ];
            if matches!(
                &variant,
                GeneratedCertificateChain::CriticalUnknown(
                    CertificateChainCriticalUnknownExtension::Issuer
                )
            ) {
                issuer_params
                    .custom_extensions
                    .push(critical_unknown_x509_extension());
            } else if matches!(
                &variant,
                GeneratedCertificateChain::CriticalUnsupported(
                    CertificateChainCriticalUnsupportedParsedExtension::Issuer
                )
            ) {
                issuer_params
                    .custom_extensions
                    .push(critical_extended_key_usage_x509_extension());
            }
        }
    }
    let issuer_cert = issuer_params.self_signed(&issuer_key).expect_value();
    let issuer = Issuer::new(issuer_params, issuer_key);

    let leaf_key = RcgenKeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).expect_value();
    let mut leaf_params = test_certificate_params("iso-leaf.example", "ISO Bridge Test Leaf");
    if !matches!(&variant, GeneratedCertificateChain::NoncriticalLeafKeyUsage) {
        leaf_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    }
    match &variant {
        GeneratedCertificateChain::NoncriticalLeafKeyUsage => leaf_params
            .custom_extensions
            .push(noncritical_key_usage_digital_signature_extension()),
        GeneratedCertificateChain::CriticalUnknown(
            CertificateChainCriticalUnknownExtension::Leaf,
        ) => {
            leaf_params
                .custom_extensions
                .push(critical_unknown_x509_extension());
        }
        GeneratedCertificateChain::CriticalUnsupported(
            CertificateChainCriticalUnsupportedParsedExtension::Leaf,
        ) => {
            leaf_params
                .custom_extensions
                .push(critical_extended_key_usage_x509_extension());
        }
        _ => {}
    }
    let leaf_cert = leaf_params.signed_by(&leaf_key, &issuer).expect_value();

    signed_pacs008_xml_with_certificate_chain_material(
        &leaf_key,
        &[leaf_cert.der().as_ref(), issuer_cert.der().as_ref()],
    )
}

fn critical_unknown_x509_extension() -> CustomExtension {
    let mut extension =
        CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 55555, 42], vec![0x05, 0x00]);
    extension.set_criticality(true);
    extension
}

fn critical_extended_key_usage_x509_extension() -> CustomExtension {
    let mut extension = CustomExtension::from_oid_content(
        &[2, 5, 29, 37],
        vec![
            0x30, 0x0a, 0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01,
        ],
    );
    extension.set_criticality(true);
    extension
}

fn certificate_policies_x509_extension(policy_oids: &[&[u64]]) -> CustomExtension {
    let mut policies = Vec::new();
    for policy_oid in policy_oids {
        policies.extend(der_sequence(der_oid(policy_oid)));
    }
    CustomExtension::from_oid_content(&[2, 5, 29, 32], der_sequence(policies))
}

fn unsupported_policy_processing_x509_extension(
    extension: UnsupportedPolicyProcessingExtension,
) -> CustomExtension {
    match extension {
        UnsupportedPolicyProcessingExtension::PolicyMappings => {
            let mut mapping = Vec::new();
            mapping.extend(der_oid(TEST_X509_POLICY_OID_ARCS));
            mapping.extend(der_oid(TEST_X509_WRONG_POLICY_OID_ARCS));
            CustomExtension::from_oid_content(&[2, 5, 29, 33], der_sequence(der_sequence(mapping)))
        }
        UnsupportedPolicyProcessingExtension::PolicyConstraints => {
            CustomExtension::from_oid_content(&[2, 5, 29, 36], vec![0x30, 0x03, 0x80, 0x01, 0x00])
        }
        UnsupportedPolicyProcessingExtension::InhibitAnyPolicy => {
            CustomExtension::from_oid_content(&[2, 5, 29, 54], vec![0x02, 0x01, 0x00])
        }
    }
}

fn der_oid(arcs: &[u64]) -> Vec<u8> {
    assert!(
        arcs.len() >= 2,
        "OID fixtures must include at least two arcs"
    );
    assert!(
        arcs[0] <= 2,
        "OID first arc must fit DER object identifier rules"
    );
    assert!(
        arcs[0] == 2 || arcs[1] < 40,
        "OID second arc must fit DER object identifier rules"
    );
    let mut encoded = Vec::new();
    append_der_oid_arc(&mut encoded, arcs[0] * 40 + arcs[1]);
    for arc in &arcs[2..] {
        append_der_oid_arc(&mut encoded, *arc);
    }
    der_tlv(0x06, encoded)
}

fn append_der_oid_arc(out: &mut Vec<u8>, arc: u64) {
    let mut bytes = vec![(arc & 0x7f) as u8];
    let mut remaining = arc >> 7;
    while remaining > 0 {
        bytes.push(((remaining & 0x7f) as u8) | 0x80);
        remaining >>= 7;
    }
    out.extend(bytes.into_iter().rev());
}

fn der_sequence(content: Vec<u8>) -> Vec<u8> {
    der_tlv(0x30, content)
}

fn der_tlv(tag: u8, content: Vec<u8>) -> Vec<u8> {
    let mut out = vec![tag];
    out.extend(der_length(content.len()));
    out.extend(content);
    out
}

fn der_length(len: usize) -> Vec<u8> {
    if len < 0x80 {
        return vec![len as u8];
    }
    let mut bytes = Vec::new();
    let mut remaining = len;
    while remaining > 0 {
        bytes.push((remaining & 0xff) as u8);
        remaining >>= 8;
    }
    bytes.reverse();
    let mut out = vec![0x80 | bytes.len() as u8];
    out.extend(bytes);
    out
}

fn noncritical_basic_constraints_ca_extension() -> CustomExtension {
    CustomExtension::from_oid_content(&[2, 5, 29, 19], vec![0x30, 0x03, 0x01, 0x01, 0xff])
}

fn noncritical_key_usage_digital_signature_key_cert_sign_extension() -> CustomExtension {
    CustomExtension::from_oid_content(&[2, 5, 29, 15], vec![0x03, 0x02, 0x02, 0x84])
}

fn critical_key_usage_digital_signature_key_cert_sign_extension() -> CustomExtension {
    let mut extension =
        CustomExtension::from_oid_content(&[2, 5, 29, 15], vec![0x03, 0x02, 0x02, 0x84]);
    extension.set_criticality(true);
    extension
}

fn noncritical_key_usage_digital_signature_extension() -> CustomExtension {
    CustomExtension::from_oid_content(&[2, 5, 29, 15], vec![0x03, 0x02, 0x07, 0x80])
}

fn critical_key_usage_digital_signature_extension() -> CustomExtension {
    let mut extension =
        CustomExtension::from_oid_content(&[2, 5, 29, 15], vec![0x03, 0x02, 0x07, 0x80]);
    extension.set_criticality(true);
    extension
}

fn validate_signed_payload(
    payload: &str,
    parsed: Option<ParsedMessage>,
    configure_profile: impl FnOnce(&mut actual::IsoBridgeProfile),
) -> Result<IsoMessageMetadata, MsgError> {
    let mut config = sample_config();
    let mut profile = signed_message_profile("require-verified");
    configure_profile(&mut profile);
    config.profiles.push(profile);
    let runtime = configured_runtime(&config);
    let parsed =
        parsed.unwrap_or_else(|| parse_message("pacs.008", payload.as_bytes()).expect_value());
    let profile = signed_profile(&runtime);
    runtime.validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
}

#[track_caller]
fn assert_config_rejected(config: actual::IsoBridge, expected: &str, case: &str) {
    let error = match Iso20022BridgeRuntime::from_config(&config) {
        Err(error) => error,
        Ok(_) => panic!("{case}: configuration was accepted"),
    };
    assert!(error.to_string().contains(expected), "{case}: {error:?}");
}

fn push_live_profile(
    config: &mut actual::IsoBridge,
    mutate: impl FnOnce(&mut actual::IsoBridgeProfile),
) {
    let mut profile = live_message_profile("pacs.008", "pacs.008.001.08");
    mutate(&mut profile);
    config.profiles.push(profile);
}

fn push_signed_profile(
    config: &mut actual::IsoBridge,
    mutate: impl FnOnce(&mut actual::IsoBridgeProfile),
) {
    let mut profile = signed_message_profile("require-verified");
    mutate(&mut profile);
    config.profiles.push(profile);
}

#[track_caller]
fn configured_runtime(config: &actual::IsoBridge) -> Iso20022BridgeRuntime {
    Iso20022BridgeRuntime::from_config(config)
        .expect_value()
        .expect_value()
}

fn sample_runtime() -> Iso20022BridgeRuntime {
    configured_runtime(&sample_config())
}

fn signed_profile(runtime: &Iso20022BridgeRuntime) -> &TradfiRailProfile {
    test_profile(&runtime, "signed-pacs008-test")
}

#[track_caller]
fn test_profile<'a>(runtime: &'a Iso20022BridgeRuntime, profile_id: &str) -> &'a TradfiRailProfile {
    runtime.resolve_profile(Some(profile_id)).expect_value()
}

#[track_caller]
fn test_profile_payload_error(
    runtime: &Iso20022BridgeRuntime,
    profile: &TradfiRailProfile,
    message_type: &str,
    payload: &str,
) -> MsgError {
    let parsed = parse_message(message_type, payload.as_bytes()).expect_value();
    runtime
        .validate_profile_submission(profile, message_type, &parsed, payload.as_bytes())
        .expect_error()
}

#[track_caller]
fn assert_signed_payload_rejected(
    payload: String,
    configure_profile: impl FnOnce(&mut actual::IsoBridgeProfile),
    case: &str,
) {
    validate_signed_payload(&payload, None, configure_profile).expect_validation_failed(case);
}

#[track_caller]
fn assert_signed_payload_accepted(
    payload: String,
    parsed: Option<ParsedMessage>,
    configure_profile: impl FnOnce(&mut actual::IsoBridgeProfile),
    expected_business_message_id: Option<&str>,
    case: &str,
) {
    let metadata = validate_signed_payload(&payload, parsed, configure_profile)
        .unwrap_or_else(|error| panic!("{case}: {error:?}"));
    assert!(metadata.embedded_signature_detected(), "{case}");
    if let Some(expected) = expected_business_message_id {
        assert_eq!(metadata.business_message_id(), Some(expected), "{case}");
    }
}

fn configure_trust_anchor(profile: &mut actual::IsoBridgeProfile, pin: String) {
    profile.signature_public_key_sha256_pins.clear();
    profile.x509_trust_anchor_sha256_pins = vec![pin];
}

fn assert_pinned_certificate_chain_rejected(fixture: CertificateChainSignedPayload, case: &str) {
    let pin = fixture.issuer_sha256;
    assert_signed_payload_rejected(
        fixture.payload,
        move |profile| configure_trust_anchor(profile, pin),
        case,
    );
}

fn assert_pinned_certificate_chain_accepted(fixture: CertificateChainSignedPayload, case: &str) {
    let pin = fixture.issuer_sha256;
    assert_signed_payload_accepted(
        fixture.payload,
        None,
        move |profile| configure_trust_anchor(profile, pin),
        None,
        case,
    );
}

fn assert_required_x509_policy_path_payload_accepted(fixture: CertificateChainSignedPayload) {
    let pin = fixture.issuer_sha256;
    assert_signed_payload_accepted(
        fixture.payload,
        None,
        move |profile| {
            configure_trust_anchor(profile, pin);
            profile.x509_required_certificate_policy_oids = vec![TEST_X509_POLICY_OID.to_owned()];
        },
        None,
        "required X.509 certificate policy path should verify",
    );
}

fn assert_required_x509_policy_path_payload_rejected(
    fixture: CertificateChainSignedPayload,
    case: &str,
) {
    let pin = fixture.issuer_sha256;
    assert_signed_payload_rejected(
        fixture.payload,
        move |profile| {
            configure_trust_anchor(profile, pin);
            profile.x509_required_certificate_policy_oids = vec![TEST_X509_POLICY_OID.to_owned()];
        },
        case,
    );
}

fn assert_x509_trust_anchor_payload_accepted(
    payload: String,
    trust_anchor_pin: String,
    configure_profile: impl FnOnce(&mut actual::IsoBridgeProfile),
    case: &str,
) {
    assert_signed_payload_accepted(
        payload,
        None,
        move |profile| {
            configure_trust_anchor(profile, trust_anchor_pin);
            configure_profile(profile);
        },
        None,
        case,
    );
}

fn assert_x509_trust_anchor_payload_rejected(
    payload: String,
    trust_anchor_pin: String,
    configure_profile: impl FnOnce(&mut actual::IsoBridgeProfile),
    case: &str,
) {
    assert_signed_payload_rejected(
        payload,
        move |profile| {
            configure_trust_anchor(profile, trust_anchor_pin);
            configure_profile(profile);
        },
        case,
    );
}

fn assert_require_verified_signed_payload_rejected(payload: String, case: &str) {
    assert_signed_payload_rejected(payload, |_| {}, case);
}

fn sample_world(asset_alias: Option<&str>) -> World {
    let (authority, _, _) = sample_account_bundle();
    let domain_id: DomainId = DomainId::try_new("test", "universal").expect_value();
    let asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "usd".parse().expect_value());
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("USD".to_owned())
        .build(&authority);
    let world = World::with([domain], [account], [asset_definition]);
    if let Some(alias_literal) = asset_alias {
        let alias: AssetDefinitionAlias = alias_literal.parse().expect_value();
        let mut block = world.block();
        let mut tx = block.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        tx.bind_asset_definition_alias(&asset_definition_id, alias, None, None, 10_000)
            .expect_value();
        tx.apply();
        block.commit();
    }
    world
}

fn write_snapshot(contents: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect_value();
    file.write_all(contents.as_bytes()).expect_value();
    file
}

fn durable_config(store: &TempDir) -> actual::IsoBridge {
    let mut config = sample_config();
    config.store_dir = Some(store.path().to_path_buf());
    config
}

fn persist_test_inbound(
    store: &TempDir,
    message_id: &str,
    business_id: &str,
    payload_hash: &str,
    transaction_hash: Option<&str>,
) -> actual::IsoBridge {
    let config = durable_config(store);
    let runtime = configured_runtime(&config);
    record_test_business_message(&runtime, message_id, business_id, payload_hash);
    if let Some(transaction_hash) = transaction_hash {
        runtime.mark_accepted(message_id, transaction_hash);
    }
    config
}

#[test]
fn parse_account_address_literal_records_error_code() {
    let (value, observation) = super::parse_account_address_literal("not-an-address");
    assert_eq!(value.as_deref(), Some("not-an-address"));
    assert!(observation.error_code().is_some());
}

#[test]
fn parse_account_address_literal_captures_domain_kind() {
    let key_pair = fixture_key_pair(0xAB);
    let account = AccountId::new(key_pair.public_key().clone());
    let address = AccountAddress::from_account_id(&account).expect_value();
    let i105 = address
        .to_i105_for_discriminant(iroha_data_model::account::address::chain_discriminant())
        .expect_value();
    let (value, observation) = super::parse_account_address_literal(&i105);
    assert!(value.is_some());
    assert_eq!(observation.error_code(), None);
    assert_eq!(observation.domain_label(), Some("default"));
}

#[test]
fn parse_account_address_literal_rejects_canonical_hex() {
    let key_pair = fixture_key_pair(0xAC);
    let account = AccountId::new(key_pair.public_key().clone());
    let address = AccountAddress::from_account_id(&account).expect_value();
    let canonical = address.canonical_hex().expect_value();
    let (value, observation) = super::parse_account_address_literal(&canonical);
    assert_eq!(value.as_deref(), Some(canonical.as_str()));
    assert_eq!(
        observation.error_code(),
        Some(AccountAddressError::UnsupportedAddressFormat.code_str())
    );
    assert_eq!(observation.domain_label(), None);
}

#[test]
fn runtime_from_config_normalises_aliases() {
    let runtime = sample_runtime();
    let resolved = runtime
        .resolve_account("gb82west12345698765432")
        .expect_value();
    let (expected_account, _, _) = sample_account_bundle();
    assert_eq!(resolved, expected_account);
}

#[test]
fn runtime_maps_alias_indices() {
    let runtime = sample_runtime();
    let index = runtime
        .resolve_alias_index("GB82 WEST 1234 5698 7654 32")
        .expect_value();
    assert_eq!(index, AliasIndex(0));
    let (alias, account) = runtime.resolve_account_by_index(index).expect_value();
    assert_eq!(alias, "GB82WEST12345698765432");
    let (expected_account, _, _) = sample_account_bundle();
    assert_eq!(account, expected_account);
}

#[test]
fn runtime_exposes_reference_data_snapshots() {
    let runtime = sample_runtime();
    assert_eq!(
        runtime.reference_data().isin_cusip().state(),
        SnapshotState::Missing
    );
}

#[test]
fn runtime_resolves_default_profile() {
    let runtime = sample_runtime();
    assert_eq!(runtime.default_profile().id, "generic-iso20022");
    assert!(runtime.resolve_profile(Some("swift-cbpr-plus")).is_some());
    assert!(runtime.resolve_profile(Some("unknown-profile")).is_none());
}

#[test]
fn runtime_from_config_rejects_invalid_profile_matrix() {
    type Case = (&'static str, fn(&mut actual::IsoBridge), &'static str);
    let cases: &[Case] = &[
        (
            "zero request-body limit",
            |config| config.max_body_bytes = 0_u64.into(),
            "max_body_bytes must be greater than zero",
        ),
        (
            "uppercase public-key pin",
            |config| {
                push_signed_profile(config, |p| {
                    p.signature_public_key_sha256_pins = vec!["AB".repeat(32)]
                })
            },
            "signature_public_key_sha256_pins",
        ),
        (
            "public-key/trust-anchor pin overlap",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_trust_anchor_sha256_pins = vec![test_p256_public_key_pin()]
                })
            },
            "must not overlap",
        ),
        (
            "trust-anchor/revocation pin overlap",
            |config| {
                push_signed_profile(config, |p| {
                    let pin = "ab".repeat(32);
                    p.x509_trust_anchor_sha256_pins = vec![pin.clone()];
                    p.revoked_certificate_sha256 = vec![pin];
                })
            },
            "must not overlap",
        ),
        (
            "uppercase revocation pin",
            |config| {
                push_signed_profile(config, |p| {
                    p.revoked_certificate_sha256 = vec!["AB".repeat(32)]
                })
            },
            "revoked_certificate_sha256",
        ),
        (
            "empty message-version allowlist",
            |config| push_live_profile(config, |p| p.message_profiles[0].versions.clear()),
            "requires at least one versions entry",
        ),
        (
            "duplicate message versions",
            |config| {
                push_live_profile(config, |p| {
                    p.message_profiles[0].versions =
                        vec!["pacs.008.001.08".into(), "PACS.008.001.08".into()]
                })
            },
            "versions entries must be duplicate-free",
        ),
        (
            "required business service without allowlist",
            |config| push_live_profile(config, |p| p.message_profiles[0].business_services.clear()),
            "requires at least one business_services entry",
        ),
        (
            "duplicate business services",
            |config| {
                push_live_profile(config, |p| {
                    p.message_profiles[0].business_services =
                        vec!["swift.cbprplus.02".into(), "SWIFT.CBPRPLUS.02".into()]
                })
            },
            "business_services entries must be duplicate-free",
        ),
        (
            "duplicate currency minor units",
            |config| {
                push_live_profile(config, |p| {
                    p.message_profiles[0].amount_minor_units = vec![
                        actual::IsoCurrencyMinorUnit {
                            currency: "usd".into(),
                            minor_units: 2,
                        },
                        actual::IsoCurrencyMinorUnit {
                            currency: "USD".into(),
                            minor_units: 3,
                        },
                    ]
                })
            },
            "duplicate currency `USD`",
        ),
        (
            "excessive currency minor units",
            |config| {
                push_live_profile(config, |p| {
                    p.message_profiles[0].amount_minor_units = vec![actual::IsoCurrencyMinorUnit {
                        currency: "USD".into(),
                        minor_units: 5,
                    }]
                })
            },
            "minor_units must be at most 4",
        ),
        (
            "padded default profile id",
            |config| config.default_profile = " generic-iso20022".into(),
            "iso_bridge default_profile must be a non-empty trimmed string",
        ),
        (
            "padded reference-dataset requirement",
            |config| {
                push_live_profile(config, |p| {
                    p.required_reference_datasets = vec![" bic-lei".into()]
                })
            },
            "required_reference_datasets entry must be a non-empty trimmed string",
        ),
        (
            "padded X.509 policy OID",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_required_certificate_policy_oids =
                        vec![format!("{TEST_X509_POLICY_OID} ")]
                })
            },
            "x509_required_certificate_policy_oids entry must be a non-empty trimmed string",
        ),
        (
            "duplicate X.509 policy OID",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_required_certificate_policy_oids =
                        vec![TEST_X509_POLICY_OID.into(), TEST_X509_POLICY_OID.into()]
                })
            },
            "x509_required_certificate_policy_oids entries must be duplicate-free",
        ),
        (
            "padded X.509 CRL DER",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_crl_der_base64 = vec![format!("{TEST_X509_CRL_EMPTY_DER_B64} ")]
                })
            },
            "x509_crl_der_base64 entry must be a non-empty trimmed string",
        ),
        (
            "duplicate X.509 CRL DER",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_crl_der_base64 = vec![
                        TEST_X509_CRL_EMPTY_DER_B64.into(),
                        TEST_X509_CRL_EMPTY_DER_B64.into(),
                    ]
                })
            },
            "x509_crl_der_base64 entries must be duplicate-free",
        ),
        (
            "too many X.509 CRL entries",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_crl_der_base64 = vec!["not-base64".into(); XMLDSIG_MAX_X509_CRLS + 1]
                })
            },
            "x509_crl_der_base64 must not contain more than",
        ),
        (
            "padded X.509 OCSP response DER",
            |config| {
                push_signed_profile(config, |p| {
                    let fixture = signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
                        TestOcspResponseStatus::Good,
                        false,
                        XML_SIGNATURE_TEST_SIGNING_TIME,
                    );
                    p.x509_ocsp_response_der_base64 =
                        vec![format!("{} ", fixture.response_der_base64)];
                })
            },
            "x509_ocsp_response_der_base64 entry must be a non-empty trimmed string",
        ),
        (
            "duplicate X.509 OCSP response DER",
            |config| {
                push_signed_profile(config, |p| {
                    let fixture = signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
                        TestOcspResponseStatus::Good,
                        false,
                        XML_SIGNATURE_TEST_SIGNING_TIME,
                    );
                    p.x509_ocsp_response_der_base64 = vec![
                        fixture.response_der_base64.clone(),
                        fixture.response_der_base64,
                    ];
                })
            },
            "x509_ocsp_response_der_base64 entries must be duplicate-free",
        ),
        (
            "too many X.509 OCSP responses",
            |config| {
                push_signed_profile(config, |p| {
                    p.x509_ocsp_response_der_base64 =
                        vec!["not-base64".into(); XMLDSIG_MAX_X509_OCSP_RESPONSES + 1]
                })
            },
            "x509_ocsp_response_der_base64 must not contain more than",
        ),
        (
            "duplicate override profile ids",
            |config| {
                config
                    .profiles
                    .push(live_message_profile("pacs.008", "pacs.008.001.08"));
                config
                    .profiles
                    .push(live_message_profile("pacs.008", "pacs.008.001.08"));
            },
            "duplicate profile id `pacs.008-live-test`",
        ),
        (
            "duplicate reference-dataset requirements",
            |config| {
                push_live_profile(config, |p| {
                    p.required_reference_datasets = vec!["bic-lei".into(), "BIC_LEI".into()]
                })
            },
            "required_reference_datasets entries must be duplicate-free",
        ),
        (
            "duplicate message family/direction",
            |config| {
                push_live_profile(config, |p| {
                    let duplicate = p.message_profiles[0].clone();
                    p.message_profiles.push(duplicate);
                })
            },
            "message_profiles entries must be unique by message_type and direction",
        ),
    ];
    for &(case, mutate, expected) in cases {
        let mut config = sample_config();
        mutate(&mut config);
        assert_config_rejected(config, expected, case);
    }
}

#[test]
fn runtime_from_config_rejects_blank_allowlist_matrix() {
    type Case = (
        &'static str,
        [&'static str; 4],
        fn(&mut actual::IsoMessageProfile, String),
    );
    let cases: &[Case] = &[
        (
            "message version",
            ["", " ", " pacs.008.001.08", "pacs.008.001.08 "],
            |p, value| p.versions = vec![value],
        ),
        (
            "business service",
            ["", " ", " swift.cbprplus.02", "swift.cbprplus.02 "],
            |p, value| p.business_services = vec![value],
        ),
    ];
    for &(case, values, mutate) in cases {
        for value in values {
            let mut config = sample_config();
            push_live_profile(&mut config, |p| {
                mutate(&mut p.message_profiles[0], value.into())
            });
            assert_config_rejected(config, "non-empty trimmed strings", case);
        }
    }
}

#[test]
fn runtime_from_config_rejects_padded_profile_field_matrix() {
    type Case = (&'static str, fn(&mut actual::IsoBridge), &'static str);
    let cases: &[Case] = &[
        (
            "profile id",
            |c| push_live_profile(c, |p| p.id = " padded-profile".into()),
            "iso_bridge profile id must be a non-empty trimmed string",
        ),
        (
            "rail",
            |c| push_live_profile(c, |p| p.rail = " swift-cbpr-plus".into()),
            "rail must be a non-empty trimmed string",
        ),
        (
            "embedded signature policy",
            |c| {
                push_live_profile(c, |p| {
                    p.embedded_signature_policy = Some(" reject-unsupported".into())
                })
            },
            "ISO embedded signature policy must be a non-empty trimmed string",
        ),
        (
            "message type",
            |c| {
                push_live_profile(c, |p| {
                    p.message_profiles[0].message_type = " pacs.008".into()
                })
            },
            "message_type must be a non-empty trimmed string",
        ),
        (
            "direction",
            |c| push_live_profile(c, |p| p.message_profiles[0].direction = " inbound".into()),
            "direction must be a non-empty trimmed string",
        ),
        (
            "structured-address mode",
            |c| {
                push_live_profile(c, |p| {
                    p.message_profiles[0].structured_address_mode = " permissive".into()
                })
            },
            "structured_address_mode must be a non-empty trimmed string",
        ),
        (
            "minor-unit currency",
            |c| {
                push_live_profile(c, |p| {
                    p.message_profiles[0].amount_minor_units = vec![actual::IsoCurrencyMinorUnit {
                        currency: " USD".into(),
                        minor_units: 2,
                    }]
                })
            },
            "amount_minor_units currency must be a non-empty trimmed string",
        ),
    ];
    for &(case, mutate, expected) in cases {
        let mut config = sample_config();
        mutate(&mut config);
        assert_config_rejected(config, expected, case);
    }
}

#[test]
fn runtime_from_config_rejects_malformed_revocation_der_matrix() {
    let crls = [
        vec![0x02, 0x01, 0x00],
        vec![0x30, 0x00],
        vec![0x30, 0x03, 0x02, 0x01, 0x00],
        vec![0x30, 0x81, 0x00],
    ];
    for der in crls {
        let mut config = sample_config();
        push_signed_profile(&mut config, |p| {
            p.x509_crl_der_base64 = vec![BASE64_STANDARD.encode(der)]
        });
        assert_config_rejected(
            config,
            "x509_crl_der_base64 entries must parse as DER CRLs",
            "malformed X.509 CRL DER",
        );
    }

    let ocsp_responses = [
        vec![0x02, 0x01, 0x00],
        vec![0x30, 0x00],
        vec![0x30, 0x03, 0x02, 0x01, 0x00],
        vec![
            0x30, 0x16, 0x0A, 0x01, 0x01, 0xA0, 0x11, 0x30, 0x0F, 0x06, 0x09, 0x2B, 0x06, 0x01,
            0x05, 0x05, 0x07, 0x30, 0x01, 0x01, 0x04, 0x02, 0x30, 0x00,
        ],
    ];
    for der in ocsp_responses {
        let mut config = sample_config();
        push_signed_profile(&mut config, |p| {
            p.x509_ocsp_response_der_base64 = vec![BASE64_STANDARD.encode(der)]
        });
        assert_config_rejected(
            config,
            "x509_ocsp_response_der_base64 entries must parse as DER OCSP responses",
            "malformed X.509 OCSP response DER",
        );
    }
}

#[test]
fn profile_validation_records_metadata_for_generic_messages() {
    let runtime = sample_runtime();
    let parsed = sample_pacs008();
    let metadata = runtime
        .validate_profile_submission(
            runtime.default_profile(),
            "pacs.008",
            &parsed,
            b"profile payload",
        )
        .expect_value();
    assert_eq!(metadata.profile_id(), Some("generic-iso20022"));
    assert_eq!(metadata.message_type(), Some("pacs.008"));
    assert!(metadata.payload_hash().is_some());
    assert!(metadata.reference_snapshot_id().is_some());
    assert!(!metadata.embedded_signature_detected());
}

#[test]
fn profile_validation_records_reference_snapshot_checksum() {
    let snapshot = r#"{
        "version":"2024-05-01",
        "source":"GLEIF sample",
        "entries":[
            {"bic":"DEUTDEFF","lei":"5493001KJTIIGC8Y1R12"}
        ]
    }"#;
    let file = write_snapshot(snapshot);
    let mut config = sample_config();
    config.reference_data.bic_lei_path = Some(file.path().to_path_buf());
    let runtime = configured_runtime(&config);
    let parsed = sample_pacs008();
    let expected_snapshot_id = runtime.reference_data().snapshot_id();

    let metadata = runtime
        .validate_profile_submission(
            runtime.default_profile(),
            "pacs.008",
            &parsed,
            b"profile payload",
        )
        .expect_value();

    assert_eq!(
        metadata.reference_snapshot_id(),
        Some(expected_snapshot_id.as_str())
    );
    assert_ne!(
        expected_snapshot_id,
        ReferenceDataSnapshots::from_config(&actual::IsoReferenceData::default()).snapshot_id()
    );
}

#[test]
fn live_profile_accepts_bah_fields_with_data_pdu_prefixes() {
    let mut config = sample_config();
    config
        .profiles
        .push(live_message_profile("pacs.008", "pacs.008.001.08"));
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "pacs.008-live-test");
    let parsed = parse_message(
        "pacs.008",
        b"DataPDU/AppHdr/BizMsgIdr=HDR-123\nDataPDU/AppHdr/MsgDefIdr=pacs.008.001.08\nDataPDU/AppHdr/CreDt=2025-01-01T12:00:00Z\nDataPDU/AppHdr/BizSvc=swift.cbprplus.02\nMsgId=m-profile\nIntrBkSttlmAmt=10.00\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect_value();

    let metadata = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_value();

    assert_eq!(metadata.business_service(), Some("swift.cbprplus.02"));
    assert_eq!(metadata.business_message_id(), Some("HDR-123"));
}

#[test]
fn live_profile_accepts_pacs009_canonical_app_header_aliases() {
    let mut config = sample_config();
    config
        .profiles
        .push(live_message_profile("pacs.009", "pacs.009.001.10"));
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "pacs.009-live-test");
    let parsed = parse_message(
        "pacs.009",
        b"AppHdr/BizMsgIdr=HDR-009\nAppHdr/MsgDefIdr=pacs.009.001.10\nAppHdr/CreDt=2025-01-01T12:00:00Z\nAppHdr/BizSvc=swift.cbprplus.02\nIntrBkSttlmAmt=2500\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-03\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nInstgAgt=DEUTDEFF\nInstdAgt=DEUTDEFF",
    )
    .expect_value();

    let metadata = runtime
        .validate_profile_submission(profile, "pacs.009", &parsed, b"profile payload")
        .expect_value();

    assert_eq!(metadata.business_service(), Some("swift.cbprplus.02"));
    assert_eq!(metadata.business_message_id(), Some("HDR-009"));
}

#[test]
fn live_profile_rejects_empty_required_business_service() {
    let mut config = sample_config();
    config
        .profiles
        .push(live_message_profile("pacs.008", "pacs.008.001.08"));
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "pacs.008-live-test");
    let parsed = parse_message(
        "pacs.008",
        b"DataPDU/AppHdr/BizMsgIdr=HDR-EMPTY-SVC\nDataPDU/AppHdr/MsgDefIdr=pacs.008.001.08\nDataPDU/AppHdr/CreDt=2025-01-01T12:00:00Z\nDataPDU/AppHdr/BizSvc=\nMsgId=m-profile\nIntrBkSttlmAmt=10.00\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect_value();

    let err = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_error();

    assert!(matches!(err, MsgError::MissingField("AppHdr/BizSvc")));
}

#[test]
fn profile_validation_rejects_selected_profile_message_type_mismatch() {
    let mut config = sample_config();
    config
        .profiles
        .push(live_message_profile("pacs.009", "pacs.009.001.10"));
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "pacs.009-live-test");
    let parsed = sample_pacs008();

    let err = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_error();

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn live_profile_rejects_app_header_message_definition_mismatch() {
    let mut config = sample_config();
    config
        .profiles
        .push(live_message_profile("pacs.008", "pacs.008.001.08"));
    let runtime = configured_runtime(&config);
    let profile = test_profile(&runtime, "pacs.008-live-test");
    let parsed = parse_message(
        "pacs.008",
        b"DataPDU/AppHdr/BizMsgIdr=HDR-MISMATCH\nDataPDU/AppHdr/MsgDefIdr=pacs.009.001.10\nDataPDU/AppHdr/CreDt=2025-01-01T12:00:00Z\nDataPDU/AppHdr/BizSvc=swift.cbprplus.02\nMsgId=m-profile\nIntrBkSttlmAmt=10.00\nIntrBkSttlmCcy=USD\nIntrBkSttlmDt=2024-01-01\nDbtrAcct=GB82WEST12345698765432\nCdtrAcct=GB82WEST12345698765432\nDbtrAgt=DEUTDEFF\nCdtrAgt=DEUTDEFF",
    )
    .expect_value();

    let err = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_error();

    assert!(matches!(err, MsgError::UnknownMessageType));
}

#[test]
fn require_verified_profile_accepts_supported_signed_payload_matrix() {
    type Case = (&'static str, fn() -> String, Option<&'static str>);
    let cases: &[Case] = &[
        ("valid P-256 XMLDSig/XAdES", signed_pacs008_xml, None),
        (
            "XAdES SignedProperties reference",
            signed_pacs008_xml_with_signed_properties_reference,
            Some("sig-001"),
        ),
        (
            "prefixed XAdES SignedProperties reference",
            signed_pacs008_xml_with_prefixed_xades_signed_properties,
            Some("sig-001"),
        ),
        (
            "comments under no-comments C14N",
            signed_pacs008_xml_with_comments,
            Some("sig-001"),
        ),
        (
            "character references in payload digest",
            signed_pacs008_xml_with_character_reference_message_id,
            Some("sig&001"),
        ),
        (
            "xml namespace attribute in payload digest",
            signed_pacs008_xml_with_xml_namespace_attribute,
            Some("sig-001"),
        ),
        (
            "prefixed attribute in payload digest",
            signed_pacs008_xml_with_prefixed_attribute,
            Some("sig-001"),
        ),
        (
            "xml namespace attribute in SignedInfo",
            signed_pacs008_xml_with_signed_info_xml_namespace_attribute,
            Some("sig-001"),
        ),
        (
            "same-document ID reference",
            signed_pacs008_xml_with_same_document_reference,
            Some("sig-001"),
        ),
        (
            "reference C14N transform",
            signed_pacs008_xml_with_reference_c14n_transform,
            Some("sig-001"),
        ),
        (
            "inherited prefixed SignedInfo attribute",
            signed_pacs008_xml_with_signed_info_inherited_prefixed_attribute,
            Some("sig-001"),
        ),
        (
            "prefixed SignedInfo namespace",
            signed_pacs008_xml_with_prefixed_signature_namespace,
            None,
        ),
        (
            "Sgntr-wrapped signature carrier",
            signed_pacs008_xml_with_sgntr_signature_carrier,
            None,
        ),
        (
            "inclusive C14N with unused inherited namespace",
            signed_pacs008_xml_with_inclusive_unused_signature_namespace,
            None,
        ),
        (
            "fixed-width ECDSA SignatureValue",
            signed_pacs008_xml_with_fixed_width_signature_value,
            None,
        ),
        (
            "self-closing SignedInfo methods",
            signed_pacs008_xml_with_self_closing_signed_info,
            None,
        ),
    ];
    for &(case, build_payload, expected_id) in cases {
        assert_signed_payload_accepted(build_payload(), None, |_| {}, expected_id, case);
    }
}

#[test]
fn require_verified_profile_rejects_invalid_signed_payload_matrix() {
    let cases: &[(&str, fn() -> String)] = &[
        (
            "prefixed XAdES with wrong namespace",
            signed_pacs008_xml_with_wrong_prefixed_xades_namespace,
        ),
        (
            "unprefixed XAdES with wrong default namespace",
            signed_pacs008_xml_with_wrong_default_xades_namespace,
        ),
        (
            "same-document reference outside signature carrier",
            signed_pacs008_xml_with_header_only_same_document_reference,
        ),
        (
            "prefixed signature with wrong namespace",
            signed_pacs008_xml_with_wrong_prefixed_signature_namespace,
        ),
        (
            "unprefixed signature with wrong default namespace",
            signed_pacs008_xml_with_wrong_default_signature_namespace,
        ),
        (
            "exclusive bytes declared as inclusive C14N",
            signed_pacs008_xml_with_exclusive_bytes_declared_as_inclusive,
        ),
        (
            "raw self-closing SignedInfo signature",
            signed_pacs008_xml_with_raw_self_closing_signed_info_signature,
        ),
        (
            "extra Sgntr signature carrier",
            signed_pacs008_xml_with_extra_sgntr_carrier,
        ),
    ];
    for &(case, build_payload) in cases {
        assert_require_verified_signed_payload_rejected(build_payload(), case);
    }
}

#[test]
fn require_verified_profile_rejects_unreferenced_signed_properties() {
    let payload = signed_pacs008_xml().replacen(
        r##"<Object><QualifyingProperties Target="#sig-001"/></Object>"##,
        &format!(
            r##"<Object><QualifyingProperties Target="#sig-001">{}</QualifyingProperties></Object>"##,
            signed_properties_xml("unsigned-props-001")
        ),
        1,
    );

    assert_require_verified_signed_payload_rejected(
        payload,
        "unreferenced SignedProperties must fail closed",
    );
}

#[test]
fn require_verified_profile_rejects_duplicate_signed_properties() {
    let payload = signed_pacs008_xml_with_signed_properties_reference().replacen(
        "</SignedProperties>",
        &format!(
            "</SignedProperties>{}",
            signed_properties_xml("unsigned-props-002")
        ),
        1,
    );

    assert_require_verified_signed_payload_rejected(
        payload,
        "duplicate SignedProperties must fail closed",
    );
}

#[test]
fn require_verified_profile_rejects_signed_signing_time_unsupported_attribute() {
    let signed_properties_id = "signed-props-001";
    let signed_properties = format!(
        concat!(
            r#"<SignedProperties Id="{id}"><SignedSignatureProperties>"#,
            r#"<SigningTime Source="unsupported">{signing_time}</SigningTime>"#,
            "</SignedSignatureProperties></SignedProperties>"
        ),
        id = signed_properties_id,
        signing_time = XML_SIGNATURE_TEST_SIGNING_TIME
    );
    let payload =
        signed_pacs008_xml_with_signed_properties(signed_properties_id, &signed_properties);

    assert_require_verified_signed_payload_rejected(
        payload,
        "unsupported signed SigningTime attributes must fail closed",
    );
}

#[test]
fn require_verified_profile_accepts_xades_signing_certificate_v2_binding() {
    let fixture = signed_pacs008_xml_with_certificate_chain_signed_properties_reference();
    let mut config = sample_config();
    let mut profile = signed_message_profile("require-verified");
    profile.signature_public_key_sha256_pins.clear();
    profile.x509_trust_anchor_sha256_pins = vec![fixture.issuer_sha256];
    config.profiles.push(profile);
    let runtime = configured_runtime(&config);
    let parsed = parse_message("pacs.008", fixture.payload.as_bytes()).expect_value();
    let profile = signed_profile(&runtime);

    let metadata = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, fixture.payload.as_bytes())
        .expect_value();

    assert!(metadata.embedded_signature_detected());
    assert_eq!(metadata.business_message_id(), Some("sig-001"));
}

#[test]
fn require_verified_profile_accepts_supported_canonicalization_algorithms() {
    for c14n_algorithm in [XML_C14N_1_1, XML_EXCLUSIVE_C14N_1_0] {
        let mut config = sample_config();
        config
            .profiles
            .push(signed_message_profile("require-verified"));
        let runtime = configured_runtime(&config);
        let payload = signed_pacs008_xml_with_c14n_algorithm(c14n_algorithm);
        let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();
        let profile = test_profile(&runtime, "signed-pacs008-test");

        runtime
            .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
            .expect_value();
    }
}

#[test]
fn supported_xml_canonicalizer_acceptance_matrix() {
    let cases = [
        (
            "empty elements and sorted attributes",
            r#"<A z='last' xmlns="urn:test" a="first"><B /></A>"#,
            r#"<A xmlns="urn:test" a="first" z="last"><B></B></A>"#,
        ),
        (
            "character references",
            r#"<A attr='&quot;&amp;&lt;&apos;&#x9;&#10;&#xD;'>one&amp;&lt;&gt;&#13;</A>"#,
            r#"<A attr="&quot;&amp;&lt;'&#x9;&#xA;&#xD;">one&amp;&lt;&gt;&#xD;</A>"#,
        ),
        (
            "xml namespace attributes",
            r#"<A z='last' xml:lang="en" a="first" xml:id='id-1'></A>"#,
            r#"<A a="first" z="last" xml:id="id-1" xml:lang="en"></A>"#,
        ),
        (
            "prefixed attributes",
            r#"<A xmlns:z="urn:z" z:flag="yes" b="2" xmlns:a="urn:a" a:flag="no"></A>"#,
            r#"<A xmlns:a="urn:a" xmlns:z="urn:z" b="2" a:flag="no" z:flag="yes"></A>"#,
        ),
        (
            "inherited prefixed attributes",
            r#"<A xmlns:p="urn:p"><B p:flag="true"></B></A>"#,
            r#"<A xmlns:p="urn:p"><B p:flag="true"></B></A>"#,
        ),
        (
            "comments under no-comments C14N",
            "<!--before--><A><!--inside--><B>value<!--text comment--></B><!--tail--></A><!--after-->",
            "<A><B>value</B></A>",
        ),
        (
            "locally declared prefixes",
            r#"<ds:A xmlns:ds="urn:test"><ds:B /></ds:A>"#,
            r#"<ds:A xmlns:ds="urn:test"><ds:B></ds:B></ds:A>"#,
        ),
    ];
    for (case, xml, expected) in cases {
        assert_eq!(
            canonicalize_supported_xml(xml).expect_value(),
            expected,
            "{case}"
        );
    }
}

#[test]
fn supported_xml_canonicalizer_rejection_matrix() {
    let cases = [
        ("unterminated comment", "<A><!--unterminated</A>"),
        ("malformed comment", "<A><!--bad--comment--></A>"),
        ("custom entity", "<A>&custom;</A>"),
        ("unterminated entity", "<A>&amp</A>"),
        ("zero character reference", "<A>&#0;</A>"),
        ("surrogate character reference", "<A>&#xD800;</A>"),
        ("uppercase hex marker", "<A>&#X41;</A>"),
        ("out-of-range character reference", "<A>&#x110000;</A>"),
        ("CDATA terminator in text", "<A>bad]]>tail</A>"),
        ("rebound xml prefix", r#"<A xmlns:xml="urn:not-xml"></A>"#),
        (
            "default XML namespace",
            r#"<A xmlns="http://www.w3.org/XML/1998/namespace"></A>"#,
        ),
        (
            "declared xmlns prefix",
            r#"<A xmlns:xmlns="http://www.w3.org/2000/xmlns/"></A>"#,
        ),
        (
            "aliased XML namespace",
            r#"<A xmlns:bad="http://www.w3.org/XML/1998/namespace"></A>"#,
        ),
        (
            "aliased xmlns namespace",
            r#"<A xmlns:bad="http://www.w3.org/2000/xmlns/"></A>"#,
        ),
        ("unbound prefixed attribute", r#"<A p:id="id-1"></A>"#),
        (
            "duplicate expanded attribute",
            r#"<A xmlns:p="urn:same" xmlns:q="urn:same" p:id="one" q:id="two"></A>"#,
        ),
        ("missing inherited prefix context", "<ds:A></ds:A>"),
        (
            "attribute whitespace rewrite",
            "<A value='line\nbreak'></A>",
        ),
    ];
    for (case, xml) in cases {
        canonicalize_supported_xml(xml).expect_validation_failed(case);
    }
}

#[test]
fn supported_xml_canonicalizer_omits_legal_xml_namespace_declaration() {
    let canonical = canonicalize_supported_xml(
        r#"<A xmlns:xml="http://www.w3.org/XML/1998/namespace" xml:lang="en"><B xml:id="b-1"></B></A>"#,
    )
    .expect_value();

    assert_eq!(canonical, r#"<A xml:lang="en"><B xml:id="b-1"></B></A>"#);

    let inherited_namespaces = vec![CanonicalXmlAttribute {
        name: "xmlns:xml".to_owned(),
        value: XML_NS.to_owned(),
        kind: CanonicalXmlAttributeKind::Namespace,
    }];
    let canonical = canonicalize_supported_xml_with_mode(
        r#"<A xml:space="preserve"></A>"#,
        &inherited_namespaces,
        CanonicalXmlMode::Inclusive,
    )
    .expect_value();

    assert_eq!(canonical, r#"<A xml:space="preserve"></A>"#);
}

#[test]
fn supported_xml_reference_target_resolves_same_document_id() {
    let xml = r#"<A><B xml:id="target"><C Id="other"></C></B></A>"#;
    let target = xml_signature_reference_target(xml, "#target").expect_value();

    assert_eq!(target.xml, r#"<B xml:id="target"><C Id="other"></C></B>"#);
}

#[test]
fn supported_xml_reference_target_carries_inherited_namespaces() {
    let xml =
        r#"<Root xmlns:p="urn:p"><p:Payload Id="target"><p:Child></p:Child></p:Payload></Root>"#;
    let target = xml_signature_reference_target(xml, "#target").expect_value();
    let canonical = canonicalize_supported_xml_with_inherited_namespaces(
        target.xml,
        &target.inherited_namespaces,
    )
    .expect_value();

    assert_eq!(
        canonical,
        r#"<p:Payload xmlns:p="urn:p" Id="target"><p:Child></p:Child></p:Payload>"#
    );
}

#[test]
fn supported_xml_reference_target_rejects_invalid_same_document_uris() {
    for uri in [
        "target",
        "https://example.invalid/#target",
        "#",
        "#bad:prefix",
    ] {
        xml_signature_reference_target(r#"<A Id="target"></A>"#, uri)
            .expect_validation_failed("unsupported Reference URIs must fail closed");
    }

    xml_signature_reference_target(r#"<A Id="dup"><B Id="dup"></B></A>"#, "#dup")
        .expect_validation_failed("duplicate same-document IDs must fail closed");

    xml_signature_reference_target(r#"<A xmlns:p="urn:test" p:Id="target"></A>"#, "#target")
        .expect_validation_failed("namespace-qualified non-xml ID attributes must fail closed");
}

#[test]
fn supported_xml_reference_transform_accepts_optional_c14n_transform() {
    let valid = format!(
        r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
    );
    assert_eq!(
        supported_xml_signature_reference_c14n_mode(&valid).expect_value(),
        CanonicalXmlMode::Exclusive
    );

    let valid_with_c14n = format!(
        r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><Transform Algorithm="{XML_C14N_1_0}"></Transform></Transforms></Reference>"#
    );
    assert_eq!(
        supported_xml_signature_reference_c14n_mode(&valid_with_c14n).expect_value(),
        CanonicalXmlMode::Inclusive
    );

    let valid_with_transform_comments = format!(
        r#"<Reference URI=""><Transforms><!--before--><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><!--after--></Transforms></Reference>"#
    );
    assert_eq!(
        supported_xml_signature_reference_c14n_mode(&valid_with_transform_comments).expect_value(),
        CanonicalXmlMode::Exclusive
    );

    for reference in [
        format!(
            r#"<Reference URI="" Id="ref-001"><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference ds:URI="" xmlns:ds="{XMLDSIG_NS}"><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        r#"<Reference URI=""><Transforms></Transforms></Reference>"#.to_owned(),
        format!(
            r#"<Reference URI=""><Transforms Id="transforms-001"><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Id="transform-001" Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform ds:Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}" xmlns:ds="{XMLDSIG_NS}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Ignored></Ignored><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><Ignored></Ignored></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms><DigestValue>AQ==</DigestValue></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms><DigestValue>AQ==</DigestValue><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Object></Object><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></Reference>"#
        ),
        r#"<Reference URI=""><Transforms><Transform Algorithm="urn:unsupported"></Transform></Transforms></Reference>"#
            .to_owned(),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><Transform Algorithm="urn:unsupported"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"><XPath>not-supported</XPath></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><Transform Algorithm="{XML_C14N_1_0}"><InclusiveNamespaces PrefixList="unused"></InclusiveNamespaces></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms><Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform></Transforms></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform></Reference>"#
        ),
        format!(
            r#"<Reference URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform><Transform Algorithm="{XML_C14N_1_0}"></Transform><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"#
        ),
    ] {
        supported_xml_signature_reference_c14n_mode(&reference)
            .expect_validation_failed("missing, reordered, extra, or unsupported transforms must fail closed");
    }
}

#[test]
fn supported_xml_signature_reference_rejects_wrong_prefixed_namespace() {
    let inherited_namespaces = vec![CanonicalXmlNamespaceBinding {
        prefix: "ds".to_owned(),
        uri: XMLDSIG_NS.to_owned(),
    }];
    let valid = format!(
        r#"<ds:Reference URI=""><ds:Transforms><ds:Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></ds:Transform></ds:Transforms></ds:Reference>"#
    );
    assert_eq!(
        supported_xml_signature_reference_c14n_mode_with_namespaces(&valid, &inherited_namespaces)
            .expect_value(),
        CanonicalXmlMode::Exclusive
    );

    let wrong_transforms = format!(
        r#"<ds:Reference URI=""><bad:Transforms xmlns:bad="urn:not-xmldsig"><ds:Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></ds:Transform></bad:Transforms></ds:Reference>"#
    );
    supported_xml_signature_reference_c14n_mode_with_namespaces(
        &wrong_transforms,
        &inherited_namespaces,
    )
    .expect_validation_failed("Transforms bound outside XMLDSig must fail closed");

    let canonical = "<Document></Document>";
    let digest = BASE64_STANDARD.encode(Sha256::digest(canonical.as_bytes()));
    let wrong_digest_method = format!(
        r#"<ds:Reference URI=""><ds:DigestMethod xmlns:bad="urn:not-xmldsig" Algorithm="{XMLDSIG_SHA256}"></ds:DigestMethod><bad:DigestValue xmlns:bad="urn:not-xmldsig">{digest}</bad:DigestValue></ds:Reference>"#
    );
    verify_xml_signature_reference_digest_with_namespaces(
        &wrong_digest_method,
        canonical,
        &inherited_namespaces,
    )
    .expect_validation_failed("DigestValue bound outside XMLDSig must fail closed");
}

#[test]
fn supported_xml_signature_reference_rejects_malformed_qnames() {
    let malformed_reference = format!(
        r#"<ds::Reference xmlns:ds="{XMLDSIG_NS}" URI=""><Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms></ds::Reference>"#
    );
    supported_xml_signature_reference_c14n_mode(&malformed_reference)
        .expect_validation_failed("malformed XMLDSig Reference QName must fail closed");

    let malformed_transform = format!(
        r#"<Reference URI=""><Transforms><ds::Transform xmlns:ds="{XMLDSIG_NS}" Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></ds::Transform></Transforms></Reference>"#
    );
    supported_xml_signature_reference_c14n_mode(&malformed_transform)
        .expect_validation_failed("malformed direct XMLDSig Transform QName must fail closed");

    let canonical = "<Document></Document>";
    let digest = BASE64_STANDARD.encode(Sha256::digest(canonical.as_bytes()));
    let malformed_digest_method = format!(
        r#"<Reference URI=""><ds::DigestMethod xmlns:ds="{XMLDSIG_NS}" Algorithm="{XMLDSIG_SHA256}"></ds::DigestMethod><DigestValue>{digest}</DigestValue></Reference>"#
    );
    verify_xml_signature_reference_digest(&malformed_digest_method, canonical)
        .expect_validation_failed("malformed namespace-bound DigestMethod QName must fail closed");
}

#[test]
fn supported_xml_signed_properties_reference_requires_supported_c14n_transform() {
    let valid = format!(
        r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
    );
    assert_eq!(
        signed_properties_reference_c14n_mode(&valid).expect_value(),
        CanonicalXmlMode::Exclusive
    );

    for reference in [
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}" Id="ref-001"><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        r##"<Reference URI="#signed-props-001" Type="http://uri.etsi.org/01903#SignedProperties"><Transforms></Transforms></Reference>"##
            .to_owned(),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms Id="transforms-001"><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Id="transform-001" Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Ignored></Ignored><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms><DigestValue>AQ==</DigestValue></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms><DigestValue>AQ==</DigestValue><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Object></Object><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Reference>"##
        ),
        r##"<Reference URI="#signed-props-001" Type="http://uri.etsi.org/01903#SignedProperties"><Transforms><Transform Algorithm="urn:unsupported"></Transform></Transforms></Reference>"##
            .to_owned(),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"><InclusiveNamespaces PrefixList="ds"></InclusiveNamespaces></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Algorithm="{XML_EXCLUSIVE_C14N_1_0}"></Transform></Transforms><Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform></Transforms></Reference>"##
        ),
        format!(
            r##"<Reference URI="#signed-props-001" Type="{XADES_SIGNED_PROPERTIES_TYPE}"><Transforms><Transform Algorithm="{XML_C14N_1_0}"></Transform><Transform Algorithm="{XML_C14N_1_1}"></Transform></Transforms></Reference>"##
        ),
    ] {
        signed_properties_reference_c14n_mode(&reference)
            .expect_validation_failed("SignedProperties references require one supported C14N transform");
    }
}

#[test]
fn supported_xml_reference_digest_rejects_digest_method_unsupported_attributes() {
    let canonical = "<Document></Document>";
    let digest = BASE64_STANDARD.encode(Sha256::digest(canonical.as_bytes()));
    let valid = format!(
        r#"<Reference URI=""><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue></Reference>"#
    );
    verify_xml_signature_reference_digest(&valid, canonical).expect_value();

    let invalid = format!(
        r#"<Reference URI=""><DigestMethod Algorithm="{XMLDSIG_SHA256}" Id="digest-method-001"></DigestMethod><DigestValue>{digest}</DigestValue></Reference>"#
    );
    verify_xml_signature_reference_digest(&invalid, canonical)
        .expect_validation_failed("unsupported DigestMethod attributes must fail closed");

    let namespace_qualified_algorithm = format!(
        r#"<Reference URI=""><DigestMethod ds:Algorithm="{XMLDSIG_SHA256}" xmlns:ds="{XMLDSIG_NS}"></DigestMethod><DigestValue>{digest}</DigestValue></Reference>"#
    );
    verify_xml_signature_reference_digest(&namespace_qualified_algorithm, canonical)
        .expect_validation_failed("namespace-qualified DigestMethod Algorithm must fail closed");
}

#[test]
fn supported_xml_signed_properties_reference_verifies_generated_fixture() {
    let payload = signed_pacs008_xml_with_signed_properties_reference();
    let signature_span = find_first_xml_element(&payload, "Signature").expect_value();
    let signature_xml = &payload[signature_span.start..signature_span.end];
    ensure_xades_qualifying_properties_target(signature_xml).expect_value();
    let signed_info_span = find_first_xml_element(signature_xml, "SignedInfo").expect_value();
    let signed_info_xml = &signature_xml[signed_info_span.start..signed_info_span.end];

    verify_xml_signature_references(
        &payload,
        signature_span,
        signature_span,
        signature_xml,
        signed_info_xml,
        &[],
    )
    .expect_value();
}

#[test]
fn supported_xml_xades_qualifying_properties_requires_direct_shape() {
    let payload = signed_pacs008_xml_with_signed_properties_reference();
    let signature_span = find_first_xml_element(&payload, "Signature").expect_value();
    let signature_xml = &payload[signature_span.start..signature_span.end];
    ensure_xades_qualifying_properties_target(signature_xml).expect_value();

    let prefixed_signature = format!(
        r##"<Signature Id="sig-001"><Object><xades:QualifyingProperties xmlns:xades="{XADES_NS}" Target="#sig-001"><xades:SignedProperties Id="signed-props-001"></xades:SignedProperties></xades:QualifyingProperties></Object></Signature>"##
    );
    ensure_xades_qualifying_properties_target(&prefixed_signature).expect_value();

    for invalid_payload in [
        format!(
            r##"<Signature Id="sig-001"><Object><xades:QualifyingProperties xmlns:xades="urn:not-xades" Target="#sig-001"><xades:SignedProperties Id="signed-props-001"></xades:SignedProperties></xades:QualifyingProperties></Object></Signature>"##
        ),
        r##"<Signature Id="sig-001"><Object><QualifyingProperties xmlns="urn:not-xades" Target="#sig-001"><SignedProperties Id="signed-props-001"></SignedProperties></QualifyingProperties></Object></Signature>"##.to_owned(),
        signed_pacs008_xml_with_signed_properties_reference().replacen(
            r##"<QualifyingProperties Target="#sig-001">"##,
            r##"<QualifyingProperties Target="#sig-001" Id="qp-001">"##,
            1,
        ),
        signed_pacs008_xml_with_signed_properties_reference()
            .replacen(
                r##"<Object><QualifyingProperties Target="#sig-001">"##,
                r##"<Object><Wrapper><QualifyingProperties Target="#sig-001">"##,
                1,
            )
            .replacen(
                "</QualifyingProperties></Object>",
                "</QualifyingProperties></Wrapper></Object>",
                1,
            ),
        signed_pacs008_xml_with_signed_properties_reference()
            .replacen("<SignedProperties", "<Wrapper><SignedProperties", 1)
            .replacen("</SignedProperties>", "</SignedProperties></Wrapper>", 1),
        signed_pacs008_xml_with_signed_properties_reference().replacen(
            "</SignedProperties>",
            "</SignedProperties><UnsignedProperties></UnsignedProperties>",
            1,
        ),
    ] {
        let signature_span =
            find_first_xml_element(&invalid_payload, "Signature").expect_value();
        let signature_xml = &invalid_payload[signature_span.start..signature_span.end];
        ensure_xades_qualifying_properties_target(signature_xml)
            .expect_validation_failed("unsupported XAdES wrapper shape must fail closed");
    }
}

#[test]
fn supported_xml_xades_signing_certificate_v2_requires_direct_cert_children() {
    let digest = BASE64_STANDARD.encode([7_u8; 32]);
    let cert = format!(
        r#"<Cert><CertDigest><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue></CertDigest></Cert>"#
    );
    let valid = format!(r#"<SigningCertificateV2>{cert}</SigningCertificateV2>"#);
    assert_eq!(
        xades_signing_certificate_v2_digests(&valid).expect_value(),
        vec![lower_hex(&[7_u8; 32])]
    );

    let prefixed_cert = format!(
        r#"<xades:Cert><xades:CertDigest xmlns:ds="{XMLDSIG_NS}"><ds:DigestMethod Algorithm="{XMLDSIG_SHA256}"></ds:DigestMethod><ds:DigestValue>{digest}</ds:DigestValue></xades:CertDigest></xades:Cert>"#
    );
    let prefixed = format!(
        r#"<xades:SigningCertificateV2 xmlns:xades="{XADES_NS}">{prefixed_cert}</xades:SigningCertificateV2>"#
    );
    assert_eq!(
        xades_signing_certificate_v2_digests(&prefixed).expect_value(),
        vec![lower_hex(&[7_u8; 32])]
    );

    for invalid in [
        format!(
            r#"<xades:SigningCertificateV2 xmlns:xades="urn:not-xades">{prefixed_cert}</xades:SigningCertificateV2>"#
        ),
        format!(r#"<SigningCertificateV2 Id="certs-001">{cert}</SigningCertificateV2>"#),
        format!(r#"<SigningCertificateV2><Wrapper>{cert}</Wrapper></SigningCertificateV2>"#),
        format!(r#"<SigningCertificateV2>{cert}<Wrapper>{cert}</Wrapper></SigningCertificateV2>"#),
    ] {
        xades_signing_certificate_v2_digests(&invalid)
            .expect_validation_failed("wrapped Cert children must fail closed");
    }
}

#[test]
fn supported_xml_xades_signing_certificate_v2_binds_ordered_chain_prefix() {
    let leaf = [1_u8; 32];
    let issuer = [2_u8; 32];
    let root = [3_u8; 32];
    let extra = [4_u8; 32];
    let key_material = XmlSignatureKeyMaterial {
        public_key: Vec::new(),
        certificate_sha256: vec![lower_hex(&leaf), lower_hex(&issuer), lower_hex(&root)],
    };

    for valid in [
        signed_properties_xml_with_signing_certificate_v2_digest_bytes("signed-props-001", &[leaf]),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, issuer],
        ),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, issuer, root],
        ),
    ] {
        verify_xades_signing_certificate_v2_binding(&valid, &key_material).expect_value();
    }

    for invalid in [
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[issuer],
        ),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, root],
        ),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, leaf],
        ),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, issuer, leaf],
        ),
        signed_properties_xml_with_signing_certificate_v2_digest_bytes(
            "signed-props-001",
            &[leaf, issuer, root, extra],
        ),
    ] {
        verify_xades_signing_certificate_v2_binding(&invalid, &key_material)
            .expect_validation_failed(
                "unordered, duplicate, or unknown chain digest must fail closed",
            );
    }
}

#[test]
fn supported_xml_xades_cert_digest_requires_direct_child() {
    let digest = BASE64_STANDARD.encode([9_u8; 32]);
    let cert_digest = format!(
        r#"<CertDigest><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue></CertDigest>"#
    );
    let valid = format!(r#"<Cert>{cert_digest}</Cert>"#);
    assert_eq!(
        xades_cert_digest_sha256(&valid).expect_value(),
        lower_hex(&[9_u8; 32])
    );

    for invalid in [
        format!(r#"<Cert Id="cert-001">{cert_digest}</Cert>"#),
        format!(
            r#"<Cert><CertDigest Id="digest-001"><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue></CertDigest></Cert>"#
        ),
        format!(
            r#"<Cert><CertDigest><DigestMethod Algorithm="{XMLDSIG_SHA256}" Id="method-001"></DigestMethod><DigestValue>{digest}</DigestValue></CertDigest></Cert>"#
        ),
        format!(r#"<Cert><Wrapper>{cert_digest}</Wrapper></Cert>"#),
        format!(r#"<Cert>{cert_digest}<Wrapper>{cert_digest}</Wrapper></Cert>"#),
        format!(
            r#"<Cert><CertDigest><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue><Other></Other></CertDigest></Cert>"#
        ),
    ] {
        xades_cert_digest_sha256(&invalid)
            .expect_validation_failed("wrapped CertDigest children must fail closed");
    }
}

#[test]
fn supported_xml_xades_signed_signature_properties_requires_direct_shape() {
    let valid = signed_properties_xml("signed-props-001");
    xades_signed_signature_properties_xml(&valid).expect_value();
    assert_eq!(
        xades_signed_properties_signing_time(&valid).expect_value(),
        Some(XML_SIGNATURE_TEST_SIGNING_TIME.to_owned())
    );

    let prefixed = signed_properties_xml_prefixed("signed-props-001", XADES_NS);
    xades_signed_signature_properties_xml(&prefixed).expect_value();
    assert_eq!(
        xades_signed_properties_signing_time(&prefixed).expect_value(),
        Some(XML_SIGNATURE_TEST_SIGNING_TIME.to_owned())
    );

    for invalid in [
        signed_properties_xml_prefixed("signed-props-001", "urn:not-xades"),
        format!(
            r#"<SignedProperties Id="signed-props-001"><Wrapper>{}</Wrapper></SignedProperties>"#,
            signed_properties_xml("inner")
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><Wrapper><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></Wrapper></SignedSignatureProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></SignedSignatureProperties><SignedDataObjectProperties></SignedDataObjectProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties Profile="unsupported"><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></SignedSignatureProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningCertificate></SigningCertificate></SignedSignatureProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></SignedSignatureProperties><SignedSignatureProperties><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></SignedSignatureProperties></SignedProperties>"#
        ),
    ] {
        xades_signed_signature_properties_xml(&invalid)
            .expect_validation_failed("unsupported SignedProperties shape must fail closed");
    }

    for invalid in [
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningTime Source="unsupported">{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime></SignedSignatureProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}<Chunk></Chunk></SigningTime></SignedSignatureProperties></SignedProperties>"#
        ),
        format!(
            r#"<SignedProperties Id="signed-props-001"><SignedSignatureProperties><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}<!--comment--></SigningTime></SignedSignatureProperties></SignedProperties>"#
        ),
    ] {
        xades_signed_properties_signing_time(&invalid)
            .expect_validation_failed("unsupported SigningTime leaf shape must fail closed");
    }
}

#[test]
fn supported_xml_certificate_evaluation_time_uses_verified_signed_properties_time() {
    let parsed = parse_message("pacs.008", unsigned_pacs008_xml().as_bytes()).expect_value();
    assert!(
        xml_signature_evaluation_time(&parsed, None)
            .expect_value()
            .is_none(),
        "certificate evaluation time must not come from unsigned signature-local data"
    );

    let signed_properties = signed_properties_xml("signed-props-001");
    assert!(
        xml_signature_evaluation_time(&parsed, Some(&signed_properties))
            .expect_value()
            .is_some()
    );

    let duplicate_signing_time = signed_properties.replacen(
        "</SigningTime>",
        &format!("</SigningTime><SigningTime>{XML_SIGNATURE_TEST_SIGNING_TIME}</SigningTime>"),
        1,
    );
    xml_signature_evaluation_time(&parsed, Some(&duplicate_signing_time))
        .expect_validation_failed("duplicate signed SigningTime values must fail closed");
}
