#[test]
fn supported_xml_signature_shape_requires_direct_children() {
    assert!(
        find_first_xml_element(
            &format!(r#"<ds:Signature xmlns:ds="{XMLDSIG_NS}"></bad:Signature>"#),
            "Signature",
        )
        .is_none(),
        "opening and closing XML element QNames must match exactly"
    );

    let payload = signed_pacs008_xml();
    let signature_span = find_first_xml_element(&payload, "Signature").expect_value();
    let signature_xml = &payload[signature_span.start..signature_span.end];
    let signature_children = xml_signature_direct_child_spans(signature_xml).expect_value();
    let signed_info_xml =
        &signature_xml[signature_children.signed_info.start..signature_children.signed_info.end];
    xml_signed_info_direct_child_spans(signed_info_xml).expect_value();

    for invalid_payload in [
        signed_pacs008_xml()
            .replacen("<SignedInfo>", "<Wrapper><SignedInfo>", 1)
            .replacen("</SignedInfo>", "</SignedInfo></Wrapper>", 1),
        "<Signature><SignatureValue>AQ==</SignatureValue><SignedInfo></SignedInfo><KeyInfo></KeyInfo></Signature>"
            .to_owned(),
        "<Signature><SignedInfo></SignedInfo><KeyInfo></KeyInfo><SignatureValue>AQ==</SignatureValue></Signature>"
            .to_owned(),
        "<Signature><SignedInfo></SignedInfo><SignatureValue>AQ==</SignatureValue><Object></Object><KeyInfo></KeyInfo></Signature>"
            .to_owned(),
        signed_pacs008_xml().replacen(
            "</SignatureValue>",
            "</SignatureValue><SignatureValue>AQ==</SignatureValue>",
            1,
        ),
        signed_pacs008_xml().replacen("<KeyInfo>", "<Manifest></Manifest><KeyInfo>", 1),
        format!(
            r#"<ds:Signature xmlns:ds="{XMLDSIG_NS}"><ds:SignedInfo></bad:SignedInfo><ds:SignatureValue>AQ==</ds:SignatureValue><ds:KeyInfo></ds:KeyInfo></ds:Signature>"#
        ),
    ] {
        let signature_span = find_first_xml_element(&invalid_payload, "Signature")
            .expect_value();
        let signature_xml = &invalid_payload[signature_span.start..signature_span.end];
        xml_signature_direct_child_spans(signature_xml)
            .expect_validation_failed("unsupported Signature shape must fail closed");
    }

    for invalid_signed_info in [
        format!(
            r#"<SignedInfo><SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod><CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod><Reference URI=""></Reference></SignedInfo>"#
        ),
        format!(
            r#"<SignedInfo><CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod><Reference URI=""></Reference><SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod></SignedInfo>"#
        ),
        signed_info_xml
            .replacen(
                "<CanonicalizationMethod",
                "<Wrapper><CanonicalizationMethod",
                1,
            )
            .replacen("</CanonicalizationMethod>", "</CanonicalizationMethod></Wrapper>", 1),
        signed_info_xml.replacen("</SignatureMethod>", "</SignatureMethod><Object></Object>", 1),
        signed_info_xml.replacen(
            "</SignatureMethod>",
            &format!(
                r#"</SignatureMethod><SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod>"#
            ),
            1,
        ),
    ] {
        xml_signed_info_direct_child_spans(&invalid_signed_info)
            .expect_validation_failed("unsupported SignedInfo shape must fail closed");
    }
}

#[test]
fn supported_xml_p256_signature_rejects_all_zero_signature_material() {
    decode_p256_xmldsig_signature(&[0_u8; P256_XMLDSIG_SIGNATURE_LEN])
        .expect_validation_failed("all-zero fixed-width P-256 signatures must fail closed");
}

#[test]
fn supported_xml_p256_der_signature_rejects_all_zero_signature_material() {
    decode_p256_der_signature(&[0_u8; 72])
        .expect_validation_failed("all-zero DER P-256 signatures must fail closed");
}

#[test]
fn supported_p256_der_signature_rejects_high_s() {
    let signing_key = xml_signature_test_signing_key();
    let signature: P256Signature = signing_key.sign(b"high-s der regression");
    let low_s = low_s_p256_signature(signature);
    decode_p256_der_signature(low_s.to_der().as_bytes()).expect_value();

    let high_s = high_s_p256_signature(low_s);
    signing_key
        .verifying_key()
        .verify(b"high-s der regression", &high_s)
        .expect_value();

    decode_p256_der_signature(high_s.to_der().as_bytes())
        .expect_validation_failed("high-S DER P-256 signatures must fail closed");
}

#[test]
fn supported_xml_p256_public_key_rejects_all_zero_coordinate_material() {
    let mut public_key = Vec::with_capacity(P256_UNCOMPRESSED_SEC1_PUBLIC_KEY_LEN);
    public_key.push(0x04);
    public_key.extend_from_slice(&[0u8; 64]);

    ensure_xml_signature_p256_public_key(&public_key)
        .expect_validation_failed("all-zero P-256 public-key coordinates must fail closed");
}

#[test]
fn supported_xml_p256_signature_rejects_high_s() {
    let signing_key = xml_signature_test_signing_key();
    let signature: P256Signature = signing_key.sign(b"high-s regression");
    let low_s = low_s_p256_signature(signature);
    decode_p256_xmldsig_signature(low_s.to_bytes().as_slice()).expect_value();
    decode_p256_xmldsig_signature(low_s.to_der().as_bytes()).expect_value();

    let high_s = high_s_p256_signature(low_s);
    signing_key
        .verifying_key()
        .verify(b"high-s regression", &high_s)
        .expect_value();

    for signature_value in [
        high_s.to_bytes().to_vec(),
        high_s.to_der().as_bytes().to_vec(),
    ] {
        decode_p256_xmldsig_signature(&signature_value)
            .expect_validation_failed("high-S P-256 signatures must fail closed");
    }
}

#[test]
fn supported_xml_required_base64_rejects_duplicate_children() {
    decode_required_child_base64(
        r#"<Reference><DigestValue>AQ==</DigestValue><DigestValue>Ag==</DigestValue></Reference>"#,
        "DigestValue",
    )
    .expect_validation_failed("duplicate required base64 children must fail closed");

    decode_required_child_base64(
        r#"<Reference><DigestValue Id="digest-001">AQ==</DigestValue></Reference>"#,
        "DigestValue",
    )
    .expect_validation_failed("required base64 attributes must fail closed");

    decode_required_child_base64(
        r#"<Reference><DigestValue><Chunk>AQ==</Chunk></DigestValue></Reference>"#,
        "DigestValue",
    )
    .expect_validation_failed("nested required base64 markup must fail closed");

    decode_required_child_base64(
        r#"<Reference><DigestValue>A<!--comment-->Q==</DigestValue></Reference>"#,
        "DigestValue",
    )
    .expect_validation_failed("required base64 comments must fail closed");
}

#[test]
fn supported_xml_key_material_enforces_key_info_shape() {
    let signing_key = xml_signature_test_signing_key();
    let public_key = BASE64_STANDARD.encode(
        signing_key
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes(),
    );
    let valid = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&valid, None).expect_value();

    let inherited_namespaces = vec![CanonicalXmlNamespaceBinding {
        prefix: "ds".to_owned(),
        uri: XMLDSIG_NS.to_owned(),
    }];
    let prefixed = format!(
        r#"<ds:KeyInfo><ds:KeyValue><ds:ECKeyValue><ds:NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></ds:NamedCurve><ds:PublicKey>{public_key}</ds:PublicKey></ds:ECKeyValue></ds:KeyValue></ds:KeyInfo>"#
    );
    xml_signature_key_material_with_namespaces(&prefixed, None, &inherited_namespaces)
        .expect_value();

    let wrong_key_value_namespace = format!(
        r#"<ds:KeyInfo><bad:KeyValue xmlns:bad="urn:not-xmldsig"><ds:ECKeyValue><ds:NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></ds:NamedCurve><ds:PublicKey>{public_key}</ds:PublicKey></ds:ECKeyValue></bad:KeyValue></ds:KeyInfo>"#
    );
    xml_signature_key_material_with_namespaces(
        &wrong_key_value_namespace,
        None,
        &inherited_namespaces,
    )
    .expect_validation_failed("KeyValue bound outside XMLDSig must fail closed");

    let malformed_public_key = BASE64_STANDARD.encode([1_u8, 2, 3]);
    let malformed_public_key_xml = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{malformed_public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&malformed_public_key_xml, None)
        .expect_validation_failed("malformed P-256 public-key bytes must fail closed");

    let compressed_public_key = BASE64_STANDARD.encode(
        signing_key
            .verifying_key()
            .to_encoded_point(true)
            .as_bytes(),
    );
    let compressed_public_key_xml = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{compressed_public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&compressed_public_key_xml, None)
        .expect_validation_failed("compressed P-256 public-key bytes must fail closed");

    let duplicate = format!(
        "<Signature><KeyInfo><PublicKey>{public_key}</PublicKey><PublicKey>{public_key}</PublicKey></KeyInfo></Signature>"
    );
    xml_signature_key_material(&duplicate, None)
        .expect_validation_failed("duplicate PublicKey elements must fail closed");

    let mixed = format!(
        "<Signature><KeyInfo><PublicKey>{public_key}</PublicKey><X509Data><X509Certificate>AQ==</X509Certificate></X509Data></KeyInfo></Signature>"
    );
    xml_signature_key_material(&mixed, None)
        .expect_validation_failed("mixed PublicKey and X509Certificate material must fail closed");

    let wrong_curve = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="urn:oid:1.3.132.0.34"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&wrong_curve, None)
        .expect_validation_failed("unsupported public-key curves must fail closed");

    let missing_key_value = format!(
        r#"<Signature><KeyInfo><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&missing_key_value, None)
        .expect_validation_failed("PublicKey must be wrapped in KeyValue/ECKeyValue");

    let public_key_outside_ec_key_value = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve></ECKeyValue><PublicKey>{public_key}</PublicKey></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&public_key_outside_ec_key_value, None)
        .expect_validation_failed("PublicKey outside ECKeyValue must fail closed");

    let key_info_extra_child = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue><RetrievalMethod></RetrievalMethod></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&key_info_extra_child, None)
        .expect_validation_failed("unsupported KeyInfo child elements must fail closed");

    let key_value_extra_child = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue><ECParameters></ECParameters></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&key_value_extra_child, None)
        .expect_validation_failed("unsupported KeyValue child elements must fail closed");

    let ec_key_value_extra_child = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey><ECParameters></ECParameters></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&ec_key_value_extra_child, None)
        .expect_validation_failed("unsupported ECKeyValue child elements must fail closed");

    let key_info_text = format!(
        r#"<Signature><KeyInfo>text<KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&key_info_text, None)
        .expect_validation_failed("non-whitespace KeyInfo text must fail closed");

    let key_info_attribute = format!(
        r#"<Signature><KeyInfo Id="key-001"><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&key_info_attribute, None)
        .expect_validation_failed("unsupported KeyInfo attributes must fail closed");

    let key_value_attribute = format!(
        r#"<Signature><KeyInfo><KeyValue Id="key-value-001"><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&key_value_attribute, None)
        .expect_validation_failed("unsupported KeyValue attributes must fail closed");

    let ec_key_value_attribute = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue Type="named"><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&ec_key_value_attribute, None)
        .expect_validation_failed("unsupported ECKeyValue attributes must fail closed");

    let named_curve_attribute = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}" Type="named"></NamedCurve><PublicKey>{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&named_curve_attribute, None)
        .expect_validation_failed("unsupported NamedCurve attributes must fail closed");

    let public_key_attribute = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey Encoding="base64">{public_key}</PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&public_key_attribute, None)
        .expect_validation_failed("unsupported PublicKey attributes must fail closed");

    let public_key_nested_markup = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}<Chunk></Chunk></PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&public_key_nested_markup, None)
        .expect_validation_failed("nested PublicKey markup must fail closed");

    let public_key_comment = format!(
        r#"<Signature><KeyInfo><KeyValue><ECKeyValue><NamedCurve URI="{XMLDSIG_P256_NAMED_CURVE}"></NamedCurve><PublicKey>{public_key}<!--comment--></PublicKey></ECKeyValue></KeyValue></KeyInfo></Signature>"#
    );
    xml_signature_key_material(&public_key_comment, None)
        .expect_validation_failed("PublicKey comments must fail closed");

    let certificate_without_x509_data =
        "<Signature><KeyInfo><X509Certificate>AQ==</X509Certificate></KeyInfo></Signature>";
    xml_signature_key_material(certificate_without_x509_data, None)
        .expect_validation_failed("X509Certificate outside X509Data must fail closed");

    let duplicate_x509_data = concat!(
        "<Signature><KeyInfo><X509Data><X509Certificate>AQ==</X509Certificate></X509Data>",
        "<X509Data><X509Certificate>Ag==</X509Certificate></X509Data></KeyInfo></Signature>"
    );
    xml_signature_key_material(duplicate_x509_data, None)
        .expect_validation_failed("duplicate X509Data wrappers must fail closed");

    let x509_data_extra_child = concat!(
        "<Signature><KeyInfo><X509Data><X509Certificate>AQ==</X509Certificate>",
        "<X509IssuerSerial></X509IssuerSerial></X509Data></KeyInfo></Signature>"
    );
    xml_signature_key_material(x509_data_extra_child, None)
        .expect_validation_failed("unsupported X509Data child elements must fail closed");

    let x509_data_attribute = concat!(
        "<Signature><KeyInfo><X509Data Id=\"certs-001\">",
        "<X509Certificate>AQ==</X509Certificate></X509Data></KeyInfo></Signature>"
    );
    xml_signature_key_material(x509_data_attribute, None)
        .expect_validation_failed("unsupported X509Data attributes must fail closed");

    let x509_certificate_attribute = concat!(
        "<Signature><KeyInfo><X509Data>",
        "<X509Certificate Encoding=\"base64\">AQ==</X509Certificate>",
        "</X509Data></KeyInfo></Signature>"
    );
    xml_signature_key_material(x509_certificate_attribute, None)
        .expect_validation_failed("unsupported X509Certificate attributes must fail closed");

    let x509_certificate_nested_markup = concat!(
        "<KeyInfo><X509Data><X509Certificate>AQ==<Chunk></Chunk></X509Certificate>",
        "</X509Data></KeyInfo>"
    );
    xml_signature_x509_certificates(x509_certificate_nested_markup)
        .expect_validation_failed("nested X509Certificate markup must fail closed");

    let x509_certificate_comment = concat!(
        "<KeyInfo><X509Data><X509Certificate>AQ==<!--comment--></X509Certificate>",
        "</X509Data></KeyInfo>"
    );
    xml_signature_x509_certificates(x509_certificate_comment)
        .expect_validation_failed("X509Certificate comments must fail closed");

    let missing_key_info = format!("<Signature><PublicKey>{public_key}</PublicKey></Signature>");
    xml_signature_key_material(&missing_key_info, None)
        .expect_validation_failed("PublicKey outside KeyInfo must fail closed");

    let out_of_scope = format!(
        "<Signature><PublicKey>{public_key}</PublicKey><KeyInfo><PublicKey>{public_key}</PublicKey></KeyInfo></Signature>"
    );
    xml_signature_key_material(&out_of_scope, None)
        .expect_validation_failed("key material outside KeyInfo must fail closed");
}

#[test]
fn supported_xml_x509_certificate_chain_bounds_reject_duplicates_and_overlong_chains() {
    let valid = (0..XML_SIGNATURE_MAX_X509_CERTIFICATES)
        .map(|index| vec![index as u8])
        .collect::<Vec<_>>();
    ensure_xml_signature_certificate_chain_bounds(&valid).expect_value();

    let empty = Vec::new();
    ensure_xml_signature_certificate_chain_bounds(&empty)
        .expect_validation_failed("empty X509 chain must fail closed");

    let duplicate = vec![vec![1_u8], vec![1_u8]];
    ensure_xml_signature_certificate_chain_bounds(&duplicate)
        .expect_validation_failed("duplicate X509 DER entries must fail closed");

    let overlong = (0..=XML_SIGNATURE_MAX_X509_CERTIFICATES)
        .map(|index| vec![index as u8])
        .collect::<Vec<_>>();
    ensure_xml_signature_certificate_chain_bounds(&overlong)
        .expect_validation_failed("overlong X509 chain must fail closed");
}

#[test]
fn supported_xml_xades_cert_digest_rejects_duplicate_methods() {
    let digest = BASE64_STANDARD.encode([0_u8; 32]);
    let cert_xml = format!(
        r#"<Cert><CertDigest><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod><DigestValue>{digest}</DigestValue></CertDigest></Cert>"#
    );
    xades_cert_digest_sha256(&cert_xml)
        .expect_validation_failed("duplicate XAdES CertDigest methods must fail closed");
}

#[test]
fn der_reader_rejects_noncanonical_lengths_and_integers() {
    let mut valid_long_form = vec![0x30, 0x81, 0x80];
    valid_long_form.extend([0_u8; 128]);
    let element = der_expect_single(&valid_long_form, 0x30).expect_value();
    assert_eq!(element.value.len(), 128);

    let mut leading_zero_length = vec![0x30, 0x82, 0x00, 0x80];
    leading_zero_length.extend([0_u8; 128]);
    der_expect_single(&leading_zero_length, 0x30)
        .expect_validation_failed("long-form DER length with leading zero must fail closed");

    let mut unnecessary_long_form = vec![0x30, 0x81, 0x7f];
    unnecessary_long_form.extend([0_u8; 127]);
    der_expect_single(&unnecessary_long_form, 0x30)
        .expect_validation_failed("long-form DER length below 128 must fail closed");

    assert_eq!(der_integer_value(&[0]).expect_value(), 0);
    assert_eq!(der_integer_value(&[0x7f]).expect_value(), 127);
    assert_eq!(der_integer_value(&[0x00, 0x80]).expect_value(), 128);
    der_integer_value(&[0x00, 0x7f])
        .expect_validation_failed("unneeded leading zero in DER integer must fail closed");
    der_integer_value(&[0x80])
        .expect_validation_failed("negative DER integer encodings must fail closed");
}

#[test]
fn ocsp_parser_rejects_unsupported_extensions() {
    fn test_ocsp_single_response_der(include_extensions: bool) -> Vec<u8> {
        let algorithm_identifier = der_sequence(der_tlv(0x06, OID_SHA256_DER.to_vec()));
        let cert_id = der_sequence(
            [
                algorithm_identifier,
                der_tlv(0x04, vec![0x11; 32]),
                der_tlv(0x04, vec![0x22; 32]),
                der_tlv(0x02, vec![0x01]),
            ]
            .concat(),
        );
        let mut content = [
            cert_id,
            der_tlv(0x80, Vec::new()),
            der_tlv(0x18, b"20260601141606Z".to_vec()),
            der_tlv(0xA0, der_tlv(0x18, b"21260508141606Z".to_vec())),
        ]
        .concat();
        if include_extensions {
            content.extend(der_tlv(0xA1, der_sequence(Vec::new())));
        }
        der_sequence(content)
    }

    fn test_ocsp_response_data_der(include_extensions: bool) -> Vec<u8> {
        let mut content = [
            der_tlv(0x82, vec![0x33; 20]),
            der_tlv(0x18, b"20260601141606Z".to_vec()),
            der_sequence(test_ocsp_single_response_der(false)),
        ]
        .concat();
        if include_extensions {
            content.extend(der_tlv(0xA1, der_sequence(Vec::new())));
        }
        der_sequence(content)
    }

    let single_response = test_ocsp_single_response_der(false);
    let single_response = der_expect_single(&single_response, 0x30)
        .expect_value()
        .value;
    parse_ocsp_single_response(single_response).expect_value();

    let single_response_with_extensions = test_ocsp_single_response_der(true);
    let single_response_with_extensions = der_expect_single(&single_response_with_extensions, 0x30)
        .expect_value()
        .value;
    let err = match parse_ocsp_single_response(single_response_with_extensions) {
        Ok(_) => panic!("unsupported SingleResponse extensions must fail closed"),
        Err(err) => err,
    };
    assert!(matches!(err, MsgError::ValidationFailed));

    let response_data = test_ocsp_response_data_der(false);
    let response_data = der_expect_single(&response_data, 0x30).expect_value().value;
    parse_ocsp_response_data(response_data).expect_value();

    let response_data_with_extensions = test_ocsp_response_data_der(true);
    let response_data_with_extensions = der_expect_single(&response_data_with_extensions, 0x30)
        .expect_value()
        .value;
    let err = match parse_ocsp_response_data(response_data_with_extensions) {
        Ok(_) => panic!("unsupported ResponseData extensions must fail closed"),
        Err(err) => err,
    };
    assert!(matches!(err, MsgError::ValidationFailed));

    for response_der_base64 in [
        TEST_X509_OCSP_GOOD_RESPONSE_DER_B64,
        TEST_X509_OCSP_REVOKED_RESPONSE_DER_B64,
        TEST_X509_OCSP_DELEGATED_GOOD_RESPONSE_DER_B64,
        TEST_X509_OCSP_DELEGATED_GOOD_NO_CERTS_RESPONSE_DER_B64,
    ] {
        let response_der = BASE64_STANDARD.decode(response_der_base64).expect_value();
        let err = match parse_ocsp_response_der(&response_der) {
            Ok(_) => panic!("legacy OCSP fixture with unsupported extensions must fail closed"),
            Err(err) => err,
        };
        assert!(matches!(err, MsgError::ValidationFailed));
    }
}

#[test]
fn supported_xml_canonicalizer_applies_inherited_root_namespace() {
    let inherited_namespaces = vec![CanonicalXmlAttribute {
        name: "xmlns:ds".to_owned(),
        value: XMLDSIG_NS.to_owned(),
        kind: CanonicalXmlAttributeKind::Namespace,
    }];
    let canonical = canonicalize_supported_xml_with_inherited_namespaces(
        "<ds:A><ds:B /></ds:A>",
        &inherited_namespaces,
    )
    .expect_value();

    assert_eq!(
        canonical,
        r#"<ds:A xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:B></ds:B></ds:A>"#
    );
}

#[test]
fn supported_xml_canonicalizer_distinguishes_inclusive_and_exclusive_namespaces() {
    let inherited_namespaces = vec![
        CanonicalXmlAttribute {
            name: "xmlns:ds".to_owned(),
            value: XMLDSIG_NS.to_owned(),
            kind: CanonicalXmlAttributeKind::Namespace,
        },
        CanonicalXmlAttribute {
            name: "xmlns:unused".to_owned(),
            value: "urn:unused".to_owned(),
            kind: CanonicalXmlAttributeKind::Namespace,
        },
    ];
    let inclusive = canonicalize_supported_xml_with_mode(
        "<ds:A><ds:B /></ds:A>",
        &inherited_namespaces,
        CanonicalXmlMode::Inclusive,
    )
    .expect_value();
    let exclusive = canonicalize_supported_xml_with_mode(
        "<ds:A><ds:B /></ds:A>",
        &inherited_namespaces,
        CanonicalXmlMode::Exclusive,
    )
    .expect_value();

    assert_eq!(
        inclusive,
        r#"<ds:A xmlns:ds="http://www.w3.org/2000/09/xmldsig#" xmlns:unused="urn:unused"><ds:B></ds:B></ds:A>"#
    );
    assert_eq!(
        exclusive,
        r#"<ds:A xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:B></ds:B></ds:A>"#
    );
}

#[test]
fn require_verified_profile_rejects_unpinned_public_key() {
    let payload = signed_pacs008_xml();

    validate_signed_payload(&payload, None, |profile| {
        profile.signature_public_key_sha256_pins.clear();
        profile.signature_public_key_sha256_pins = vec!["11".repeat(32)];
    })
    .expect_validation_failed("require-verified must fail closed for unpinned XMLDSig keys");
}

#[test]
fn require_verified_profile_accepts_same_document_reference_with_inherited_namespace() {
    let mut config = sample_config();
    config
        .profiles
        .push(signed_message_profile("require-verified"));
    let runtime = configured_runtime(&config);
    let payload = signed_pacs008_xml_with_inherited_namespace_same_document_reference();
    let parsed = sample_pacs008();
    let profile = signed_profile(&runtime);

    let metadata = runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_value();

    assert!(metadata.embedded_signature_detected());
    assert_eq!(metadata.business_message_id(), Some("m-profile"));
}

#[test]
fn require_verified_profile_accepts_pinned_certificate_chain_matrix() {
    for (fixture, expectation) in [
        (
            signed_pacs008_xml_with_certificate_chain(),
            "certificate chain ending at a pinned issuer must pass",
        ),
        (
            signed_pacs008_xml_with_three_certificate_chain(1),
            "pathLenConstraint=1 should allow one subordinate intermediate CA",
        ),
    ] {
        assert_pinned_certificate_chain_accepted(fixture, expectation);
    }
}

#[test]
fn require_verified_profile_accepts_x509_certificate_chain_trust_anchor() {
    let payload = signed_pacs008_xml_with_x509_certificate_chain();

    let metadata = validate_signed_payload(&payload, None, |profile| {
        profile.signature_public_key_sha256_pins.clear();
        profile.x509_trust_anchor_sha256_pins = vec![fixture_certificate_pin(
            TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64,
        )];
    })
    .expect_value();

    assert!(metadata.embedded_signature_detected());
}

#[test]
fn require_verified_profile_rejects_invalid_x509_xades_signing_certificate_v2_matrix() {
    enum Case {
        Missing,
        WrongDigest,
        WrongAlgorithm,
        Duplicate,
        OutsideSignatureProperties,
    }

    let cases = [
        (
            Case::Missing,
            "X.509 XAdES signatures must identify the signing certificate",
        ),
        (
            Case::WrongDigest,
            "XAdES SigningCertificateV2 digest must match the signer leaf",
        ),
        (
            Case::WrongAlgorithm,
            "XAdES SigningCertificateV2 must use SHA-256 cert digests",
        ),
        (
            Case::Duplicate,
            "duplicate XAdES SigningCertificateV2 entries must fail closed",
        ),
        (
            Case::OutsideSignatureProperties,
            "SigningCertificateV2 outside SignedSignatureProperties must fail closed",
        ),
    ];

    for (case, expectation) in cases {
        let signed_properties_xml = match case {
            Case::Missing => test_xades_signed_properties_xml(),
            Case::WrongDigest => test_xades_signed_properties_xml_for_certificate(
                TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64,
            ),
            Case::WrongAlgorithm => test_xades_signed_properties_xml_for_certificate(
                TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64,
            )
            .replace(XMLDSIG_SHA256, "urn:unsupported:sha1"),
            Case::Duplicate => {
                let signing_certificate =
                    test_xades_signing_certificate_v2_xml(TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64);
                test_xades_signed_properties_xml_with_extra(&format!(
                    "{signing_certificate}{signing_certificate}"
                ))
            }
            Case::OutsideSignatureProperties => {
                let signing_certificate =
                    test_xades_signing_certificate_v2_xml(TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64);
                format!(
                    concat!(
                        r#"<SignedProperties Id="xades-signed-props-001">"#,
                        "<SignedSignatureProperties><SigningTime>2026-06-02T00:00:00Z</SigningTime></SignedSignatureProperties>",
                        "<SignedDataObjectProperties>{signing_certificate}</SignedDataObjectProperties>",
                        "</SignedProperties>"
                    ),
                    signing_certificate = signing_certificate
                )
            }
        };
        let payload = signed_pacs008_xml_with_x509_certificate_chain_and_signed_properties(
            &signed_properties_xml,
        );

        validate_signed_payload(&payload, None, |profile| {
            profile.signature_public_key_sha256_pins.clear();
            profile.x509_trust_anchor_sha256_pins = vec![fixture_certificate_pin(
                TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64,
            )];
        })
        .expect_validation_failed(expectation);
    }
}

#[test]
fn require_verified_profile_rejects_x509_xades_signing_certificate_issuer_serial_metadata() {
    let mut config = sample_config();
    let mut profile = signed_message_profile("require-verified");
    profile.signature_public_key_sha256_pins.clear();
    profile.x509_trust_anchor_sha256_pins = vec![fixture_certificate_pin(
        TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64,
    )];
    config.profiles.push(profile);
    let runtime = configured_runtime(&config);
    let profile = signed_profile(&runtime);
    let cases = [
        "<IssuerSerial><X509IssuerName>CN=Wrong Root</X509IssuerName><X509SerialNumber>999</X509SerialNumber></IssuerSerial>",
        "<IssuerSerialV2><X509IssuerName>CN=Wrong Root</X509IssuerName><X509SerialNumber>999</X509SerialNumber></IssuerSerialV2>",
        r#"<xades:IssuerSerialV2 xmlns:xades="http://uri.etsi.org/01903/v1.3.2#" xmlns:ds="http://www.w3.org/2000/09/xmldsig#"><ds:X509IssuerName>CN=Wrong Root</ds:X509IssuerName><ds:X509SerialNumber>999</ds:X509SerialNumber></xades:IssuerSerialV2>"#,
        "<X509IssuerSerial><X509IssuerName>CN=Wrong Root</X509IssuerName><X509SerialNumber>999</X509SerialNumber></X509IssuerSerial>",
    ];

    for issuer_serial in cases {
        let signing_certificate = test_xades_signing_certificate_v2_xml_with_cert_extra(
            TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64,
            issuer_serial,
        );
        let signed_properties_xml =
            test_xades_signed_properties_xml_with_extra(&signing_certificate);
        let payload = signed_pacs008_xml_with_x509_certificate_chain_and_signed_properties(
            &signed_properties_xml,
        );
        let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();

        let err = runtime
            .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
            .expect_error();

        assert!(
            matches!(err, MsgError::ValidationFailed),
            "unexpected error for issuer/serial {issuer_serial:?}: {err:?}",
        );
    }
}

#[test]
fn require_verified_profile_rejects_public_key_xades_signing_certificate_v2() {
    let signing_key = test_p256_signing_key();
    let signed_properties_xml =
        test_xades_signed_properties_xml_for_certificate(TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64);
    let signed_properties_reference_xml =
        test_xades_signed_properties_reference_for_xml(&signed_properties_xml);
    let xades_object_xml = test_xades_object_xml(&signed_properties_xml);
    let payload = signed_pacs008_xml_with_key_info_and_xades_parts(
        &signing_key,
        &test_p256_key_info(&signing_key),
        &signed_properties_reference_xml,
        &xades_object_xml,
    );

    validate_signed_payload(&payload, None, |_| {})
        .expect_validation_failed("SigningCertificateV2 cannot authorize raw public-key KeyInfo");
}

#[test]
fn require_verified_profile_x509_signer_extension_matrix() {
    enum Pin {
        PublicKey(String),
        TrustAnchor(String),
    }
    struct Case {
        payload: String,
        pin: Pin,
        rejection: Option<&'static str>,
    }

    let cases = [
        Case {
            payload: signed_pacs008_xml_with_signer_key_usage_x509_certificate_chain(
                TEST_X509_SIGNER_KEY_USAGE_CRITICAL_LEAF_CERTIFICATE_DER_B64,
                false,
            ),
            pin: Pin::PublicKey(fixture_public_key_pin(
                TEST_X509_SIGNER_KEY_USAGE_CRITICAL_LEAF_CERTIFICATE_DER_B64,
            )),
            rejection: None,
        },
        Case {
            payload: signed_pacs008_xml_with_signer_key_usage_x509_certificate_chain(
                TEST_X509_SIGNER_KEY_USAGE_NONCRITICAL_LEAF_CERTIFICATE_DER_B64,
                false,
            ),
            pin: Pin::PublicKey(fixture_public_key_pin(
                TEST_X509_SIGNER_KEY_USAGE_CRITICAL_LEAF_CERTIFICATE_DER_B64,
            )),
            rejection: Some("direct public-key pins must not bypass non-critical signer KeyUsage"),
        },
        Case {
            payload: signed_pacs008_xml_with_signer_key_usage_x509_certificate_chain(
                TEST_X509_SIGNER_KEY_USAGE_CRITICAL_LEAF_CERTIFICATE_DER_B64,
                true,
            ),
            pin: Pin::TrustAnchor(fixture_certificate_pin(
                TEST_X509_SIGNER_KEY_USAGE_ROOT_CERTIFICATE_DER_B64,
            )),
            rejection: None,
        },
        Case {
            payload: signed_pacs008_xml_with_signer_key_usage_x509_certificate_chain(
                TEST_X509_SIGNER_KEY_USAGE_NONCRITICAL_LEAF_CERTIFICATE_DER_B64,
                true,
            ),
            pin: Pin::TrustAnchor(fixture_certificate_pin(
                TEST_X509_SIGNER_KEY_USAGE_ROOT_CERTIFICATE_DER_B64,
            )),
            rejection: Some("trust-anchor chains must not bypass non-critical signer KeyUsage"),
        },
        Case {
            payload: signed_pacs008_xml_with_unknown_critical_leaf_x509_certificate_chain(false),
            pin: Pin::PublicKey(fixture_public_key_pin(
                TEST_X509_UNKNOWN_CRITICAL_LEAF_CERTIFICATE_DER_B64,
            )),
            rejection: Some(
                "direct public-key pins must not bypass unknown critical X.509 extensions",
            ),
        },
    ];

    for Case {
        payload,
        pin,
        rejection,
    } in cases
    {
        let result = validate_signed_payload(&payload, None, move |profile| match pin {
            Pin::PublicKey(pin) => profile.signature_public_key_sha256_pins = vec![pin],
            Pin::TrustAnchor(pin) => configure_trust_anchor(profile, pin),
        });
        if let Some(expectation) = rejection {
            result.expect_validation_failed(expectation);
        } else {
            let metadata = result.expect_value();
            assert!(metadata.embedded_signature_detected());
        }
    }
}

#[test]
fn runtime_from_config_rejects_revoked_x509_trust_anchor_pin_overlap() {
    let CertificateChainSignedPayload { issuer_sha256, .. } =
        signed_pacs008_xml_with_certificate_chain();
    let mut config = sample_config();
    let mut profile = signed_message_profile("require-verified");
    profile.signature_public_key_sha256_pins.clear();
    profile.x509_trust_anchor_sha256_pins = vec![issuer_sha256.clone()];
    profile.revoked_certificate_sha256 = vec![issuer_sha256];
    config.profiles.push(profile);

    let err = match Iso20022BridgeRuntime::from_config(&config) {
        Ok(_) => panic!("trust-anchor and revoked certificate pins must be disjoint"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("x509_trust_anchor_sha256_pins")
            && err.to_string().contains("revoked_certificate_sha256"),
        "unexpected overlap error: {err:?}"
    );
}

#[test]
fn require_verified_profile_rejects_certificate_chain_with_revoked_leaf() {
    let CertificateChainSignedPayload {
        payload,
        leaf_sha256,
        issuer_sha256,
    } = signed_pacs008_xml_with_certificate_chain();

    validate_signed_payload(&payload, None, |profile| {
        profile.signature_public_key_sha256_pins.clear();
        profile.x509_trust_anchor_sha256_pins = vec![issuer_sha256];
        profile.revoked_certificate_sha256 = vec![leaf_sha256];
    })
    .expect_validation_failed(
        "revoked leaf certificate pins must override matching issuer trust pins",
    );
}

#[test]
fn require_verified_profile_rejects_invalid_certificate_chain_matrix() {
    let cases = [
        (
            "non-CA issuer",
            signed_pacs008_xml_with_certificate_chain_policy(false, true, true),
        ),
        (
            "issuer without keyCertSign",
            signed_pacs008_xml_with_certificate_chain_policy(true, false, true),
        ),
        (
            "non-critical issuer basicConstraints",
            signed_pacs008_xml_with_certificate_chain_noncritical_issuer_basic_constraints(),
        ),
        (
            "non-critical issuer KeyUsage",
            signed_pacs008_xml_with_certificate_chain_noncritical_issuer_key_usage(),
        ),
        (
            "unsupported certificate algorithm",
            signed_pacs008_xml_with_p384_issuer_certificate_chain(),
        ),
        (
            "compressed leaf SPKI",
            signed_pacs008_xml_with_compressed_leaf_certificate_spki(),
        ),
        (
            "compressed issuer SPKI",
            signed_pacs008_xml_with_compressed_issuer_certificate_spki(),
        ),
        (
            "leaf without digitalSignature",
            signed_pacs008_xml_with_certificate_chain_policy(true, true, false),
        ),
        (
            "non-critical leaf KeyUsage",
            signed_pacs008_xml_with_certificate_chain_noncritical_leaf_key_usage(),
        ),
        (
            "leaf CA basicConstraints",
            signed_pacs008_xml_with_leaf_ca_certificate_chain(),
        ),
        (
            "expired leaf",
            signed_pacs008_xml_with_certificate_chain_options(
                true,
                true,
                true,
                CertificateChainValidity::ExpiredLeaf,
                CertificateChainIssuerName::Matching,
                false,
            ),
        ),
        (
            "future issuer",
            signed_pacs008_xml_with_certificate_chain_options(
                true,
                true,
                true,
                CertificateChainValidity::FutureIssuer,
                CertificateChainIssuerName::Matching,
                false,
            ),
        ),
        (
            "issuer distinguished-name mismatch",
            signed_pacs008_xml_with_certificate_chain_issuer_name_mismatch(),
        ),
        (
            "path-length violation",
            signed_pacs008_xml_with_three_certificate_chain(0),
        ),
        (
            "unknown critical leaf extension",
            signed_pacs008_xml_with_certificate_chain_critical_unknown_extension(
                CertificateChainCriticalUnknownExtension::Leaf,
            ),
        ),
        (
            "unknown critical issuer extension",
            signed_pacs008_xml_with_certificate_chain_critical_unknown_extension(
                CertificateChainCriticalUnknownExtension::Issuer,
            ),
        ),
        (
            "unsupported parsed critical leaf extension",
            signed_pacs008_xml_with_certificate_chain_critical_unsupported_parsed_extension(
                CertificateChainCriticalUnsupportedParsedExtension::Leaf,
            ),
        ),
        (
            "unsupported parsed critical issuer extension",
            signed_pacs008_xml_with_certificate_chain_critical_unsupported_parsed_extension(
                CertificateChainCriticalUnsupportedParsedExtension::Issuer,
            ),
        ),
        ("non-ASCII signing time", {
            let mut fixture = signed_pacs008_xml_with_certificate_chain();
            fixture.payload = fixture.payload.replace(
                XML_SIGNATURE_TEST_SIGNING_TIME,
                "\u{ff12}\u{ff10}\u{ff12}\u{ff15}-01-01T12:00:00Z",
            );
            fixture
        }),
    ];
    for (case, fixture) in cases {
        assert_pinned_certificate_chain_rejected(fixture, case);
    }
}

#[track_caller]
fn assert_require_verified_rejection_cases(cases: Vec<(String, &'static str)>) {
    for (payload, expectation) in cases {
        assert_require_verified_signed_payload_rejected(payload, expectation);
    }
}

#[test]
fn require_verified_profile_rejects_invalid_signature_and_signed_info_shape_matrix() {
    let cases = vec![
        (
            unsigned_pacs008_xml(),
            "require-verified must fail closed when the signature is absent",
        ),
        (
            signed_pacs008_xml()
                .replacen("<SignedInfo>", "<Wrapper><SignedInfo>", 1)
                .replacen("</SignedInfo>", "</SignedInfo></Wrapper>", 1),
            "wrapped SignedInfo must fail closed",
        ),
        (
            signed_pacs008_xml().replacen("<KeyInfo>", "<Manifest></Manifest><KeyInfo>", 1),
            "unsupported direct Signature children must fail closed",
        ),
        (
            {
                let payload = signed_pacs008_xml();
                let signature_value_start = payload.find("<SignatureValue>").expect_value();
                let signature_value_end =
                    payload.find("</SignatureValue>").expect_value() + "</SignatureValue>".len();
                let key_info_start = payload.find("<KeyInfo>").expect_value();
                let key_info_end = payload.find("</KeyInfo>").expect_value() + "</KeyInfo>".len();
                format!(
                    "{}{}{}{}{}",
                    &payload[..signature_value_start],
                    &payload[key_info_start..key_info_end],
                    &payload[signature_value_start..signature_value_end],
                    &payload[signature_value_end..key_info_start],
                    &payload[key_info_end..]
                )
            },
            "reordered Signature children must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</SignatureMethod>",
                "</SignatureMethod><Object></Object>",
                1,
            ),
            "unsupported direct SignedInfo children must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let canonicalization_method = format!(
                    r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod>"#
                );
                let signature_method = format!(
                    r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod>"#
                );
                signed_info.replacen(
                    &format!("{canonicalization_method}{signature_method}"),
                    &format!("{signature_method}{canonicalization_method}"),
                    1,
                )
            }),
            "reordered SignedInfo children must fail closed",
        ),
    ];

    assert_require_verified_rejection_cases(cases);
}

#[test]
fn require_verified_profile_rejects_untrusted_or_invalid_policy_x509_matrix() {
    struct Case {
        payload: String,
        trust_anchor_pin: String,
        required_policy: Option<&'static str>,
        expectation: &'static str,
    }

    let cases = [
        Case {
            payload: signed_pacs008_xml_with_x509_certificate_chain(),
            trust_anchor_pin: "22".repeat(32),
            required_policy: None,
            expectation: "untrusted X.509 chains must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_x509_certificate_chain(),
            trust_anchor_pin: fixture_certificate_pin(TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64),
            required_policy: Some(TEST_X509_POLICY_OID),
            expectation: "X.509 leaf certificates missing a required policy OID must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_policy_x509_certificate_chain(),
            trust_anchor_pin: fixture_certificate_pin(TEST_X509_POLICY_ROOT_CERTIFICATE_DER_B64),
            required_policy: Some("1.3.6.1.4.1.55555.1.2"),
            expectation: "X.509 leaf certificates with the wrong policy OID must fail closed",
        },
    ];

    for Case {
        payload,
        trust_anchor_pin,
        required_policy,
        expectation,
    } in cases
    {
        validate_signed_payload(&payload, None, move |profile| {
            configure_trust_anchor(profile, trust_anchor_pin);
            if let Some(policy) = required_policy {
                profile.x509_required_certificate_policy_oids = vec![policy.to_owned()];
            }
        })
        .expect_validation_failed(expectation);
    }
}

#[test]
fn require_verified_profile_x509_certificate_policy_path_matrix() {
    enum Fixture {
        Path(CertificatePolicyPathMode),
        Unsupported(UnsupportedPolicyProcessingExtension),
    }
    enum Expectation {
        Accepted,
        Rejected(&'static str),
    }

    let cases = [
        (
            Fixture::Path(CertificatePolicyPathMode::Required),
            Expectation::Accepted,
        ),
        (
            Fixture::Path(CertificatePolicyPathMode::AnyPolicy),
            Expectation::Accepted,
        ),
        (
            Fixture::Path(CertificatePolicyPathMode::Missing),
            Expectation::Rejected(
                "intermediate CAs without required certificate policies must fail closed",
            ),
        ),
        (
            Fixture::Path(CertificatePolicyPathMode::Wrong),
            Expectation::Rejected(
                "intermediate CAs with unrelated certificate policies must fail closed",
            ),
        ),
        (
            Fixture::Unsupported(UnsupportedPolicyProcessingExtension::PolicyMappings),
            Expectation::Rejected(
                "X.509 policy mappings require full policy-tree processing and must fail closed",
            ),
        ),
        (
            Fixture::Unsupported(UnsupportedPolicyProcessingExtension::PolicyConstraints),
            Expectation::Rejected(
                "X.509 policy constraints require full policy-tree processing and must fail closed",
            ),
        ),
        (
            Fixture::Unsupported(UnsupportedPolicyProcessingExtension::InhibitAnyPolicy),
            Expectation::Rejected(
                "X.509 inhibit-any-policy requires full policy-tree processing and must fail closed",
            ),
        ),
    ];

    for (fixture, expectation) in cases {
        let fixture = match fixture {
            Fixture::Path(mode) => {
                signed_pacs008_xml_with_policy_intermediate_x509_certificate_chain(mode)
            }
            Fixture::Unsupported(extension) => {
                signed_pacs008_xml_with_unsupported_policy_processing_x509_certificate_chain(
                    extension,
                )
            }
        };
        match expectation {
            Expectation::Accepted => {
                assert_required_x509_policy_path_payload_accepted(fixture);
            }
            Expectation::Rejected(expectation) => {
                assert_required_x509_policy_path_payload_rejected(fixture, expectation);
            }
        }
    }
}

#[test]
fn require_verified_profile_x509_crl_validation_matrix() {
    struct Case {
        payload: String,
        require_crl: bool,
        configured_crl: Option<&'static str>,
        accepted: bool,
        expectation: &'static str,
    }

    let cases = [
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None),
            require_crl: true,
            configured_crl: None,
            accepted: false,
            expectation:
                "profiles requiring CRL revocation checking must fail without CRL material",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None),
            require_crl: true,
            configured_crl: Some(TEST_X509_CRL_EMPTY_DER_B64),
            accepted: true,
            expectation:
                "configured CRL material should satisfy required signer revocation checking",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(Some(
                TEST_X509_CRL_EMPTY_DER_B64,
            )),
            require_crl: true,
            configured_crl: None,
            accepted: true,
            expectation: "embedded CRL material should satisfy required signer revocation checking",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain_at(
                None,
                "2026-05-01T12:00:00Z",
            ),
            require_crl: true,
            configured_crl: Some(TEST_X509_CRL_EMPTY_DER_B64),
            accepted: false,
            expectation:
                "CRLs whose lastUpdate is after the signed evaluation time must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None).replacen(
                r##"<Object><QualifyingProperties Target="#sig-001">"##,
                &format!(
                    r##"<Object><X509CRL>{TEST_X509_CRL_EMPTY_DER_B64}</X509CRL><QualifyingProperties Target="#sig-001">"##
                ),
                1,
            ),
            require_crl: true,
            configured_crl: None,
            accepted: false,
            expectation: "CRL material outside signed KeyInfo/X509Data must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None).replacen(
                "</X509Data></KeyInfo>",
                &format!(
                    "</X509Data><X509CRL>{TEST_X509_CRL_EMPTY_DER_B64}</X509CRL></KeyInfo>"
                ),
                1,
            ),
            require_crl: true,
            configured_crl: None,
            accepted: false,
            expectation: "CRL material outside X509Data must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None),
            require_crl: false,
            configured_crl: Some(TEST_X509_CRL_REVOKED_DER_B64),
            accepted: false,
            expectation: "configured CRL material must reject revoked signer certificates",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None),
            require_crl: true,
            configured_crl: Some(TEST_X509_CRL_EXPIRED_DER_B64),
            accepted: false,
            expectation: "expired CRLs must fail closed",
        },
        Case {
            payload: signed_pacs008_xml_with_crl_x509_certificate_chain(None),
            require_crl: true,
            configured_crl: Some(TEST_X509_CRL_OTHER_ISSUER_DER_B64),
            accepted: false,
            expectation:
                "CRLs from unrelated issuers must not satisfy signer revocation checking",
        },
    ];

    for case in cases {
        let result = validate_signed_payload(&case.payload, None, |profile| {
            configure_trust_anchor(
                profile,
                fixture_certificate_pin(TEST_X509_CRL_ROOT_CERTIFICATE_DER_B64),
            );
            if case.require_crl {
                profile.x509_require_crl_revocation_check = true;
            }
            if let Some(crl) = case.configured_crl {
                profile.x509_crl_der_base64 = vec![crl.to_owned()];
            }
        });
        if case.accepted {
            let metadata = result.unwrap_or_else(|error| panic!("{}: {error:?}", case.expectation));
            assert!(
                metadata.embedded_signature_detected(),
                "{}",
                case.expectation
            );
        } else {
            result.expect_validation_failed(case.expectation);
        }
    }
}

#[test]
fn require_verified_profile_x509_ocsp_validation_matrix() {
    #[derive(Clone, Copy)]
    enum Fixture {
        Static,
        GeneratedGood,
        GeneratedFuture,
        GeneratedRevoked,
        DelegatedWithCertificate,
        DelegatedWithoutCertificate,
    }
    #[derive(Clone, Copy)]
    enum Material {
        Missing,
        Configured,
        Embedded,
        OutsideKeyInfo,
        OutsideX509Data,
    }
    struct Case {
        fixture: Fixture,
        material: Material,
        require_ocsp: bool,
        accepted: bool,
        expectation: &'static str,
    }

    let cases = [
        Case {
            fixture: Fixture::Static,
            material: Material::Missing,
            require_ocsp: true,
            accepted: false,
            expectation: "profiles requiring OCSP revocation checking must fail without OCSP material",
        },
        Case {
            fixture: Fixture::GeneratedGood,
            material: Material::Configured,
            require_ocsp: true,
            accepted: true,
            expectation: "configured OCSP material should satisfy required signer revocation checking",
        },
        Case {
            fixture: Fixture::GeneratedGood,
            material: Material::Embedded,
            require_ocsp: true,
            accepted: true,
            expectation: "embedded OCSP material should satisfy required signer revocation checking",
        },
        Case {
            fixture: Fixture::GeneratedFuture,
            material: Material::Configured,
            require_ocsp: true,
            accepted: false,
            expectation: "OCSP responses produced after the signed evaluation time must fail closed",
        },
        Case {
            fixture: Fixture::GeneratedGood,
            material: Material::OutsideKeyInfo,
            require_ocsp: true,
            accepted: false,
            expectation: "OCSP material outside signed KeyInfo/X509Data must fail closed",
        },
        Case {
            fixture: Fixture::GeneratedGood,
            material: Material::OutsideX509Data,
            require_ocsp: true,
            accepted: false,
            expectation: "OCSP material outside X509Data must fail closed",
        },
        Case {
            fixture: Fixture::GeneratedRevoked,
            material: Material::Configured,
            require_ocsp: false,
            accepted: false,
            expectation: "configured OCSP material must reject revoked signer certificates",
        },
        Case {
            fixture: Fixture::DelegatedWithCertificate,
            material: Material::Configured,
            require_ocsp: true,
            accepted: true,
            expectation: "delegated OCSP responders with embedded responder certificates should verify",
        },
        Case {
            fixture: Fixture::DelegatedWithoutCertificate,
            material: Material::Configured,
            require_ocsp: true,
            accepted: false,
            expectation: "delegated OCSP responses must include a verifiable responder certificate",
        },
    ];

    for case in cases {
        let Case {
            fixture,
            material,
            require_ocsp,
            accepted,
            expectation,
        } = case;
        let (mut payload, trust_anchor_pin, response) = match fixture {
            Fixture::Static => (
                signed_pacs008_xml_with_ocsp_x509_certificate_chain(None),
                fixture_certificate_pin(TEST_X509_OCSP_ROOT_CERTIFICATE_DER_B64),
                None,
            ),
            Fixture::GeneratedGood | Fixture::GeneratedFuture | Fixture::GeneratedRevoked => {
                let (status, signing_time) = match fixture {
                    Fixture::GeneratedGood => (
                        TestOcspResponseStatus::Good,
                        XML_SIGNATURE_TEST_SIGNING_TIME,
                    ),
                    Fixture::GeneratedFuture => {
                        (TestOcspResponseStatus::Good, "2026-05-01T12:00:00Z")
                    }
                    Fixture::GeneratedRevoked => (
                        TestOcspResponseStatus::Revoked,
                        XML_SIGNATURE_TEST_SIGNING_TIME,
                    ),
                    _ => unreachable!(),
                };
                let fixture = signed_pacs008_xml_with_generated_ocsp_x509_certificate_chain(
                    status,
                    matches!(material, Material::Embedded),
                    signing_time,
                );
                (
                    fixture.payload,
                    fixture.trust_anchor_pin,
                    Some(fixture.response_der_base64),
                )
            }
            Fixture::DelegatedWithCertificate | Fixture::DelegatedWithoutCertificate => {
                let fixture =
                    signed_pacs008_xml_with_generated_delegated_ocsp_x509_certificate_chain(
                        matches!(fixture, Fixture::DelegatedWithCertificate),
                    );
                (
                    fixture.payload,
                    fixture.trust_anchor_pin,
                    Some(fixture.response_der_base64),
                )
            }
        };
        let configured_response = match material {
            Material::Configured => response,
            Material::OutsideKeyInfo => {
                let response = response.as_deref().expect_value();
                payload = payload.replacen(
                    r##"<Object><QualifyingProperties Target="#sig-001">"##,
                    &format!(
                        r##"<Object><EncapsulatedOCSPValue>{response}</EncapsulatedOCSPValue><QualifyingProperties Target="#sig-001">"##
                    ),
                    1,
                );
                None
            }
            Material::OutsideX509Data => {
                let response = response.as_deref().expect_value();
                payload = payload.replacen(
                    "</X509Data></KeyInfo>",
                    &format!(
                        "</X509Data><EncapsulatedOCSPValue>{response}</EncapsulatedOCSPValue></KeyInfo>"
                    ),
                    1,
                );
                None
            }
            Material::Missing | Material::Embedded => None,
        };
        let result = validate_signed_payload(&payload, None, move |profile| {
            configure_trust_anchor(profile, trust_anchor_pin);
            if require_ocsp {
                profile.x509_require_ocsp_revocation_check = true;
            }
            if let Some(response) = configured_response {
                profile.x509_ocsp_response_der_base64 = vec![response];
            }
        });
        if accepted {
            let metadata = result.unwrap_or_else(|error| panic!("{expectation}: {error:?}"));
            assert!(metadata.embedded_signature_detected(), "{expectation}");
        } else {
            result.expect_validation_failed(expectation);
        }
    }
}

#[test]
fn require_verified_profile_rejects_invalid_x509_trust_anchor_matrix() {
    let cases = [
        (
            signed_pacs008_xml_with_leaf_x509_certificate(),
            fixture_certificate_pin(TEST_X509_CHAIN_ROOT_CERTIFICATE_DER_B64),
            "leaf-only X.509 key info must not satisfy a root-anchor profile",
        ),
        (
            signed_pacs008_xml_with_leaf_x509_certificate(),
            fixture_certificate_pin(TEST_X509_CHAIN_LEAF_CERTIFICATE_DER_B64),
            "non-CA certificates must not act as X.509 trust anchors",
        ),
        (
            signed_pacs008_xml_with_leaf_x509_certificate().replace(
                "</X509Data>",
                &format!(
                    "<X509Certificate>{TEST_X509_CERTIFICATE_DER_B64}</X509Certificate></X509Data>"
                ),
            ),
            sha256_hex(
                &BASE64_STANDARD
                    .decode(TEST_X509_CERTIFICATE_DER_B64)
                    .expect_value(),
            ),
            "issuer/subject mismatches in X.509 chains must fail closed",
        ),
    ];

    for (payload, pin, expectation) in cases {
        validate_signed_payload(&payload, None, move |profile| {
            configure_trust_anchor(profile, pin);
        })
        .expect_validation_failed(expectation);
    }
}

#[test]
fn require_verified_profile_rejects_missing_or_wrong_key_pin_matrix() {
    enum Pin {
        Missing,
        Wrong,
    }

    for (payload, pin, expectation) in [
        (
            signed_pacs008_xml(),
            Pin::Missing,
            "require-verified must fail closed without a configured key pin",
        ),
        (
            signed_pacs008_xml(),
            Pin::Wrong,
            "mismatched signer public-key pins must fail closed",
        ),
        (
            signed_pacs008_xml_with_x509_certificate(),
            Pin::Missing,
            "X.509 XMLDSig payloads must fail closed without a configured key pin",
        ),
    ] {
        validate_signed_payload(&payload, None, |profile| match pin {
            Pin::Missing => profile.signature_public_key_sha256_pins.clear(),
            Pin::Wrong => profile.signature_public_key_sha256_pins = vec!["11".repeat(32)],
        })
        .expect_validation_failed(expectation);
    }
}

#[test]
fn require_verified_profile_rejects_invalid_signed_info_method_and_reference_matrix() {
    let cases = vec![
        (
            signed_pacs008_xml().replace(
                &format!(
                    r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod>"#
                ),
                &format!(
                    r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}"><InclusiveNamespaces PrefixList="unused"></InclusiveNamespaces></CanonicalizationMethod>"#
                ),
            ),
            "parameterized SignedInfo canonicalization must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let method = format!(
                    r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod>"#
                );
                let unsupported = format!(
                    r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}" Id="c14n-001"></CanonicalizationMethod>"#
                );
                signed_info.replacen(&method, &unsupported, 1)
            }),
            "unsupported SignedInfo method attributes must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let method = format!(
                    r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod>"#
                );
                let unsupported = format!(
                    r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}" Id="signature-method-001"></SignatureMethod>"#
                );
                signed_info.replacen(&method, &unsupported, 1)
            }),
            "unsupported SignedInfo method attributes must fail closed",
        ),
        ({
            let method = format!(
                r#"<CanonicalizationMethod Algorithm="{XML_C14N_1_0}"></CanonicalizationMethod>"#
            );
            signed_pacs008_xml().replace(&method, &format!("{method}{method}"))
        }, "duplicate SignedInfo canonicalization methods must fail closed"),
        (
            signed_pacs008_xml().replace(
                &format!(
                    r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod>"#
                ),
                &format!(
                    r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"><HMACOutputLength>256</HMACOutputLength></SignatureMethod>"#
                ),
            ),
            "parameterized SignatureMethod must fail closed",
        ),
        ({
            let method = format!(
                r#"<SignatureMethod Algorithm="{XMLDSIG_ECDSA_SHA256}"></SignatureMethod>"#
            );
            signed_pacs008_xml().replace(&method, &format!("{method}{method}"))
        }, "duplicate SignatureMethod elements must fail closed"),
        (
            signed_pacs008_xml()
                .replace(XMLDSIG_ECDSA_SHA256, "urn:unsupported:rsa-sha1"),
            "unsupported signature methods must fail closed",
        ),
        (
            signed_pacs008_xml().replace(
                &format!(r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod>"#),
                &format!(
                    r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}"><DigestParams>not-supported</DigestParams></DigestMethod>"#
                ),
            ),
            "parameterized DigestMethod must fail closed",
        ),
        ({
            let method =
                format!(r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod>"#);
            signed_pacs008_xml().replace(&method, &format!("{method}{method}"))
        }, "duplicate DigestMethod elements must fail closed"),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                signed_info.replacen(
                    r#"<Reference URI="">"#,
                    r#"<Reference URI="" Id="payload-ref-001">"#,
                    1,
                )
            }),
            "unsupported Reference attributes must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                signed_info.replacen(
                    "<Transforms>",
                    r#"<Transforms Id="transforms-001">"#,
                    1,
                )
            }),
            "unsupported Reference attributes must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let transform = format!(
                    r#"<Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform>"#
                );
                let unsupported = format!(
                    r#"<Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}" Id="transform-001"></Transform>"#
                );
                signed_info.replacen(&transform, &unsupported, 1)
            }),
            "unsupported Reference attributes must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let method =
                    format!(r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod>"#);
                let unsupported = format!(
                    r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}" Id="digest-method-001"></DigestMethod>"#
                );
                signed_info.replacen(&method, &unsupported, 1)
            }),
            "unsupported Reference attributes must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_info_rewrite(|signed_info| {
                let transforms = format!(
                    r#"<Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms>"#
                );
                let digest_method =
                    format!(r#"<DigestMethod Algorithm="{XMLDSIG_SHA256}"></DigestMethod>"#);
                signed_info.replacen(
                    &format!("{transforms}{digest_method}"),
                    &format!("{digest_method}{transforms}"),
                    1,
                )
            }),
            "reordered Reference children must fail closed",
        ),
        (
            signed_pacs008_xml_with_reference_c14n_transform().replace(
                &format!(r#"<Transform Algorithm="{XML_C14N_1_0}"></Transform>"#),
                &format!(
                    r#"<Transform Algorithm="{XML_C14N_1_0}"><InclusiveNamespaces PrefixList="unused"></InclusiveNamespaces></Transform>"#
                ),
            ),
            "parameterized Reference C14N transforms must fail closed",
        ),
        ({
            let wrapped = format!(
                r#"<Transforms><Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform></Transforms>"#
            );
            let unwrapped = format!(
                r#"<Transform Algorithm="{XMLDSIG_ENVELOPED_SIGNATURE}"></Transform>"#
            );
            signed_pacs008_xml().replace(&wrapped, &unwrapped)
        }, "Reference transforms outside Transforms wrapper must fail closed"),
        (
            signed_pacs008_xml_with_extra_reference_transform(),
            "Reference transforms outside the supported set must fail closed",
        ),
    ];

    assert_require_verified_rejection_cases(cases);
}

#[test]
fn require_verified_profile_rejects_signed_payload_and_properties_tampering_matrix() {
    let cases = vec![
        (
            signed_pacs008_xml().replace(">10.00<", ">10.01<"),
            "reference digest mismatch must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_properties_reference()
                .replace(XML_SIGNATURE_TEST_SIGNING_TIME, "2025-01-01T12:00:01Z"),
            "SignedProperties digest tampering must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_properties_reference()
                .replace(r##"Target="#sig-001""##, r##"Target="#other-sig""##),
            "QualifyingProperties Target must bind to the enclosing Signature Id",
        ),
        (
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
            "wrapped QualifyingProperties must fail closed",
        ),
        (
            signed_pacs008_xml_with_signed_properties_reference()
                .replacen("<SignedProperties", "<Wrapper><SignedProperties", 1)
                .replacen("</SignedProperties>", "</SignedProperties></Wrapper>", 1),
            "wrapped XAdES SignedProperties must fail closed",
        ),
    ];

    assert_require_verified_rejection_cases(cases);
}

#[test]
fn require_verified_profile_rejects_signing_certificate_v2_digest_tampering() {
    let fixture = signed_pacs008_xml_with_certificate_chain_signed_properties_reference();
    let tampered_digest = BASE64_STANDARD.encode([0u8; 32]);
    let payload = fixture
        .payload
        .replace(&fixture.signing_certificate_digest, &tampered_digest);

    validate_signed_payload(&payload, None, |profile| {
        profile.signature_public_key_sha256_pins.clear();
        profile.x509_trust_anchor_sha256_pins = vec![fixture.issuer_sha256];
    })
    .expect_validation_failed("SigningCertificateV2 digest tampering must fail closed");
}

#[test]
fn require_verified_profile_rejects_invalid_signature_value_and_public_key_matrix() {
    let cases = vec![
        (
            signed_pacs008_xml().replacen("<SignatureValue>", "<SignatureValue>A", 1),
            "invalid signature bytes must fail closed",
        ),
        (
            {
                let payload = signed_pacs008_xml();
                let signature_value_start =
                    payload.find("<SignatureValue>").expect_value() + "<SignatureValue>".len();
                let signature_value_end = payload.find("</SignatureValue>").expect_value();
                let signature_value = BASE64_STANDARD
                    .decode(&payload[signature_value_start..signature_value_end])
                    .expect_value();
                let signature = P256Signature::from_der(&signature_value).expect_value();
                let high_s = high_s_p256_signature(signature);
                let high_s_signature_value = BASE64_STANDARD.encode(high_s.to_der().as_bytes());
                format!(
                    "{}{}{}",
                    &payload[..signature_value_start],
                    high_s_signature_value,
                    &payload[signature_value_end..]
                )
            },
            "high-S SignatureValue must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</SignatureValue>",
                "</SignatureValue><SignatureValue>AA==</SignatureValue>",
                1,
            ),
            "duplicate SignatureValue elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "<SignatureValue>",
                "<SignatureValue Id=\"signature-value-001\">",
                1,
            ),
            "unsupported SignatureValue attributes must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</DigestValue>",
                "</DigestValue><DigestValue>AA==</DigestValue>",
                1,
            ),
            "duplicate DigestValue elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</PublicKey>",
                "</PublicKey><PublicKey>AA==</PublicKey>",
                1,
            ),
            "duplicate PublicKey elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen("</PublicKey>", "<Chunk></Chunk></PublicKey>", 1),
            "nested PublicKey markup must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</KeyInfo>",
                "</KeyInfo><KeyInfo><PublicKey>AQ==</PublicKey></KeyInfo>",
                1,
            ),
            "duplicate KeyInfo elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen("<KeyInfo>", "<PublicKey>AQ==</PublicKey><KeyInfo>", 1),
            "PublicKey outside KeyInfo must fail closed",
        ),
        (
            signed_pacs008_xml().replace(XMLDSIG_P256_NAMED_CURVE, "urn:oid:1.3.132.0.34"),
            "PublicKey must declare the supported P-256 NamedCurve",
        ),
    ];

    assert_require_verified_rejection_cases(cases);
}

#[test]
fn require_verified_profile_rejects_compressed_public_key() {
    let signing_key = xml_signature_test_signing_key();
    let compressed_public_key = signing_key
        .verifying_key()
        .to_encoded_point(true)
        .as_bytes()
        .to_vec();
    let payload =
        signed_pacs008_xml_with_public_key(&BASE64_STANDARD.encode(&compressed_public_key));
    let mut profile = signed_message_profile("require-verified");
    profile.signature_public_key_sha256_pins = vec![sha256_hex(&compressed_public_key)];
    let mut config = sample_config();
    config.profiles.push(profile);
    let runtime = configured_runtime(&config);
    let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();
    let profile = signed_profile(&runtime);

    runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_validation_failed("compressed SEC1 PublicKey material must fail closed");
}

#[test]
fn require_verified_profile_rejects_invalid_key_info_structure_matrix() {
    let cases = vec![
        (
            signed_pacs008_xml()
                .replace("<KeyInfo><KeyValue><ECKeyValue>", "<KeyInfo><ECKeyValue>")
                .replace(
                    "</ECKeyValue></KeyValue></KeyInfo>",
                    "</ECKeyValue></KeyInfo>",
                ),
            "PublicKey must be wrapped in KeyValue/ECKeyValue",
        ),
        (
            signed_pacs008_xml().replacen(
                "</KeyInfo>",
                "<RetrievalMethod></RetrievalMethod></KeyInfo>",
                1,
            ),
            "unsupported KeyInfo child elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</KeyValue>",
                "<ECParameters></ECParameters></KeyValue>",
                1,
            ),
            "unsupported KeyValue child elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen(
                "</ECKeyValue>",
                "<ECParameters></ECParameters></ECKeyValue>",
                1,
            ),
            "unsupported ECKeyValue child elements must fail closed",
        ),
        (
            signed_pacs008_xml().replacen("<KeyInfo>", "<KeyInfo Id=\"key-001\">", 1),
            "unsupported KeyInfo attributes must fail closed",
        ),
        (
            signed_pacs008_xml().replacen("<NamedCurve URI=", "<NamedCurve Type=\"named\" URI=", 1),
            "unsupported NamedCurve attributes must fail closed",
        ),
    ];

    assert_require_verified_rejection_cases(cases);
}

#[test]
fn require_verified_profile_rejects_invalid_x509_key_info_material_matrix() {
    enum Mutation {
        WithoutX509Data,
        ExtraX509DataChild,
        CertificateAttribute,
        CertificateNestedMarkup,
        DuplicateCertificate,
    }

    for (mutation, expectation) in [
        (
            Mutation::WithoutX509Data,
            "X509Certificate elements must be wrapped in X509Data",
        ),
        (
            Mutation::ExtraX509DataChild,
            "unsupported X509Data child elements must fail closed",
        ),
        (
            Mutation::CertificateAttribute,
            "unsupported X509Certificate attributes must fail closed",
        ),
        (
            Mutation::CertificateNestedMarkup,
            "nested X509Certificate markup must fail closed",
        ),
        (
            Mutation::DuplicateCertificate,
            "duplicate X509Certificate DER entries must fail closed",
        ),
    ] {
        let mut fixture = signed_pacs008_xml_with_certificate_chain();
        match mutation {
            Mutation::WithoutX509Data => {
                fixture.payload = fixture
                    .payload
                    .replace("<X509Data>", "")
                    .replace("</X509Data>", "");
            }
            Mutation::ExtraX509DataChild => {
                fixture.payload = fixture.payload.replacen(
                    "</X509Data>",
                    "<X509IssuerSerial></X509IssuerSerial></X509Data>",
                    1,
                );
            }
            Mutation::CertificateAttribute => {
                fixture.payload = fixture.payload.replacen(
                    "<X509Certificate>",
                    "<X509Certificate Encoding=\"base64\">",
                    1,
                );
            }
            Mutation::CertificateNestedMarkup => {
                fixture.payload = fixture.payload.replacen(
                    "</X509Certificate>",
                    "<Chunk></Chunk></X509Certificate>",
                    1,
                );
            }
            Mutation::DuplicateCertificate => {
                let certificate_start = fixture.payload.find("<X509Certificate>").expect_value();
                let certificate_end = fixture
                    .payload
                    .find("</X509Certificate>")
                    .map(|end| end + "</X509Certificate>".len())
                    .expect_value();
                let duplicate_certificate =
                    fixture.payload[certificate_start..certificate_end].to_owned();
                fixture
                    .payload
                    .insert_str(certificate_end, &duplicate_certificate);
            }
        }
        assert_pinned_certificate_chain_rejected(fixture, expectation);
    }
}

#[test]
fn require_verified_profile_rejects_mixed_public_key_and_certificate_material() {
    let payload = signed_pacs008_xml().replacen(
        "</KeyInfo>",
        "<X509Data><X509Certificate>AQ==</X509Certificate></X509Data></KeyInfo>",
        1,
    );

    assert_require_verified_signed_payload_rejected(
        payload,
        "mixed PublicKey and X509Certificate key material must fail closed",
    );
}

#[test]
fn reject_unsupported_profile_still_rejects_valid_embedded_signature() {
    let mut config = sample_config();
    config
        .profiles
        .push(signed_message_profile("reject-unsupported"));
    let runtime = configured_runtime(&config);
    let payload = signed_pacs008_xml();
    let parsed = parse_message("pacs.008", payload.as_bytes()).expect_value();
    let profile = signed_profile(&runtime);

    runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, payload.as_bytes())
        .expect_validation_failed(
            "reject-unsupported live profiles must keep rejecting signatures",
        );
}

#[test]
fn live_profile_requires_reference_datasets() {
    let runtime = sample_runtime();
    let parsed = sample_pacs008();
    let profile = test_profile(&runtime, "swift-cbpr-plus");
    runtime
        .validate_profile_submission(profile, "pacs.008", &parsed, b"profile payload")
        .expect_validation_failed("missing reference data must reject live profile");
}
