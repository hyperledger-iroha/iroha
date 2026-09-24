#[cfg(test)]
mod validation_fee_policy_proof_bridge_tests {
    use super::*;
    use std::ptr;
    #[test]
    fn request_encoder_validates_context_without_serializing_it() {
        let first_context = [1_u8; 32];
        let mut second_context = [3_u8; 32];
        second_context[0] = 9;
        let first = validation_fee_current_policy_proof_request_v1(17, first_context)
            .expect("encode first request");
        let second = validation_fee_current_policy_proof_request_v1(17, second_context)
            .expect("encode second request");
        assert_eq!(first, second);
        let decoded: ValidationFeeCurrentPolicyProofRequestV1 =
            decode_from_bytes(&first).expect("decode request");
        assert_eq!(
            decoded,
            ValidationFeeCurrentPolicyProofRequestV1 {
                version: VALIDATION_FEE_POLICY_PROOF_VERSION_V1,
                trusted_checkpoint_height: 17,
            }
        );
        assert!(
            validation_fee_current_policy_proof_request_v1(0, first_context).is_err(),
            "zero height must fail closed"
        );
        assert!(
            validation_fee_current_policy_proof_request_v1(17, [0; 32]).is_err(),
            "zero context must fail closed"
        );
        assert!(
            validation_fee_current_policy_proof_request_v1(17, [2; 32]).is_err(),
            "unmarked context must fail closed"
        );
    }
    #[test]
    fn proof_verifier_rejects_malformed_archive() {
        assert!(
            validation_fee_current_policy_proof_verify_v1(
                b"not norito",
                NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                    Hash::prehashed([1; 32]),
                )),
                [3; 32],
                1,
                [5; 32],
            )
            .is_err()
        );
    }

    fn retail_fixture() -> JsonValue {
        norito::json::from_str(include_str!(
            "../../../javascript/iroha_js/test/fixtures/retail_fee_codec_v1.json"
        ))
        .unwrap()
    }
    #[test]
    fn retail_bridge_matches_native_and_javascript_fixture() {
        let fixture = retail_fixture();
        let request = norito::json::to_vec(&fixture["request"]).unwrap();
        let assessment = norito::json::to_vec(&fixture["assessment"]).unwrap();
        assert_eq!(
            hex::encode(retail_fee_intent_hash_v1(&request).unwrap()),
            fixture["intent_hash_hex"].as_str().unwrap()
        );
        let marker = retail_fee_assessment_marker_v1(&assessment).unwrap();
        assert_eq!(
            std::str::from_utf8(&marker).unwrap(),
            fixture["marker"].as_str().unwrap()
        );
        let decoded: RetailFeeAssessmentV1 =
            norito::json::from_slice(&retail_fee_assessment_decode_v1(&marker).unwrap()).unwrap();
        let expected: RetailFeeAssessmentV1 = norito::json::from_slice(&assessment).unwrap();
        assert_eq!(decoded, expected);
        let mut trailing = marker.clone();
        trailing.extend_from_slice(b"00");
        assert!(retail_fee_assessment_decode_v1(&trailing).is_err());
        assert!(retail_fee_assessment_decode_v1(marker.to_ascii_uppercase().as_slice()).is_err());
    }
    #[test]
    fn retail_bridge_rejects_unknown_fields_and_invalid_payment_shape() {
        let mut fixture = retail_fixture();
        fixture
            .as_object_mut()
            .unwrap()
            .get_mut("request")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("exempt".into(), JsonValue::Bool(true));
        assert!(
            retail_fee_intent_hash_v1(&norito::json::to_vec(&fixture["request"]).unwrap()).is_err()
        );
        let mut request: RetailFeeQuoteRequestV1 =
            norito::json::from_value(retail_fixture()["request"].clone()).unwrap();
        request.transfers[0].amount_minor_units = 0;
        assert!(retail_fee_intent_hash_v1(&norito::json::to_vec(&request).unwrap()).is_err());
        let mut assessment: RetailFeeAssessmentV1 =
            norito::json::from_value(retail_fixture()["assessment"].clone()).unwrap();
        assessment.fee_minor = 1;
        assert!(
            retail_fee_assessment_marker_v1(&norito::json::to_vec(&assessment).unwrap()).is_err()
        );
    }
    #[test]
    fn retail_c_abi_clears_outputs_and_roundtrips() {
        let mut output = ptr::dangling_mut::<c_uchar>();
        let mut length = c_ulong::MAX;
        let status = unsafe {
            connect_norito_retail_fee_intent_hash_v1(ptr::null(), 1, &mut output, &mut length)
        };
        assert_eq!(status, ERR_RETAIL_FEE_ASSESSMENT);
        assert!(output.is_null());
        assert_eq!(length, 0);
        let input = norito::json::to_vec(&retail_fixture()["assessment"]).unwrap();
        let status = unsafe {
            connect_norito_retail_fee_assessment_marker_v1(
                input.as_ptr(),
                input.len() as c_ulong,
                &mut output,
                &mut length,
            )
        };
        assert_eq!(status, 0);
        assert!(!output.is_null());
        let actual = unsafe { slice::from_raw_parts(output, length as usize).to_vec() };
        connect_norito_free(output);
        assert_eq!(actual, retail_fee_assessment_marker_v1(&input).unwrap());
        length = c_ulong::MAX;
        let status = unsafe {
            connect_norito_retail_fee_assessment_marker_v1(
                input.as_ptr(),
                input.len() as c_ulong,
                ptr::null_mut(),
                &mut length,
            )
        };
        assert_eq!(status, ERR_NULL_PTR);
        assert_eq!(length, 0);
    }
}
