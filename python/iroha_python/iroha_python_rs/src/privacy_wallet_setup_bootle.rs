//! Unsigned registration of a public Bootle/Lantern issuer policy.
//! Only the first column is supplied. The model expands and validates the
//! unique multiplication matrix before the policy can leave the builder.
use super::{INVALID, Result};
use iroha_data_model::{
    isi::{InstructionBox, privacy::RegisterPrivacyBootleLanternIssuerPolicyV1},
    privacy::{
        BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1, BOOTLE_LANTERN_ISSUER_MATRIX_DIMENSION_V1,
        BOOTLE_LANTERN_MAX_ALLOWED_VALUES_PER_ATTRIBUTE_V1, BOOTLE_LANTERN_RING_DEGREE_V1,
        BootleLanternAllowedAttributeValuesV1, BootleLanternAttributeValueV1,
        BootleLanternIssuerPolicyLifecycleV1, BootleLanternIssuerPolicyV1,
        BootleLanternIssuerPublicMatrixV1, BootleLanternPolynomialV1,
        PrivacyBootleLanternIssuerPolicyDigestV1, PrivacyIssuerIdV1, PrivacyParameterDigestV1,
        PrivacyParameterIdV1, PrivacyPolicyIdV1,
    },
};
use norito::json::{Map, Value};

fn fixed<const N: usize>(value: &Value) -> Result<[u8; N]> {
    let text = value.as_str().ok_or(INVALID)?;
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| INVALID)?;
    if hex::encode(bytes) != text {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn array(value: &Value, size: usize) -> Result<&[Value]> {
    value
        .as_array()
        .filter(|items| items.len() == size)
        .map(Vec::as_slice)
        .ok_or(INVALID)
}

fn public_matrix(blocks: &Value) -> Result<BootleLanternIssuerPublicMatrixV1> {
    let blocks = array(blocks, BOOTLE_LANTERN_ISSUER_MATRIX_DIMENSION_V1)?;
    let mut first_column = std::array::from_fn(|_| BootleLanternPolynomialV1 {
        coefficients: Vec::new(),
    });
    for (polynomial, block) in first_column.iter_mut().zip(blocks) {
        polynomial.coefficients = array(block, BOOTLE_LANTERN_RING_DEGREE_V1)?
            .iter()
            .map(|value| u16::try_from(value.as_u64().ok_or(INVALID)?).map_err(|_| INVALID))
            .collect::<Result<_>>()?;
    }
    BootleLanternIssuerPublicMatrixV1::from_r512_first_column_blocks_v1(&first_column)
        .map_err(|_| INVALID)
}

fn allowed_values(rows: &Value) -> Result<Vec<BootleLanternAllowedAttributeValuesV1>> {
    array(rows, BOOTLE_LANTERN_ATTRIBUTE_COUNT_V1)?
        .iter()
        .map(|row| {
            // Preserve the model's lexicographic order of the 8-byte little-endian
            // encodings, including zero. An empty row denotes no value restriction.
            let values = row
                .as_array()
                .filter(|items| {
                    items.len() <= BOOTLE_LANTERN_MAX_ALLOWED_VALUES_PER_ATTRIBUTE_V1 as usize
                })
                .ok_or(INVALID)?
                .iter()
                .map(|item| fixed(item).map(BootleLanternAttributeValueV1::new))
                .collect::<Result<_>>()?;
            Ok(BootleLanternAllowedAttributeValuesV1 { values })
        })
        .collect()
}

pub(super) fn build(step: &str, params: &Map) -> Result<InstructionBox> {
    if step != "register_issuer_policy" || params.len() != 6 {
        return Err(INVALID);
    }
    let field = |name: &str| params.get(name).ok_or(INVALID);
    let mut policy = BootleLanternIssuerPolicyV1 {
        issuer_id: PrivacyIssuerIdV1::new(fixed(field("issuer_id_hex")?)?),
        policy_id: PrivacyPolicyIdV1::new(fixed(field("policy_id_hex")?)?),
        epoch: 1,
        lifecycle: BootleLanternIssuerPolicyLifecycleV1::Active,
        issuer_parameter_id: PrivacyParameterIdV1::new(fixed(field("issuer_parameter_id_hex")?)?),
        issuer_parameter_digest: PrivacyParameterDigestV1::new([0; 32]),
        issuer_public_matrix: public_matrix(field("first_column_blocks")?)?,
        required_disclosure_bitmap: u8::try_from(
            field("required_disclosure_bitmap")?
                .as_u64()
                .ok_or(INVALID)?,
        )
        .map_err(|_| INVALID)?,
        allowed_values: allowed_values(field("allowed_values")?)?,
        record_digest: PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]),
    };
    policy.issuer_parameter_digest = policy
        .computed_issuer_parameter_digest()
        .map_err(|_| INVALID)?;
    policy.record_digest = policy.computed_record_digest().map_err(|_| INVALID)?;
    policy.validate_initial().map_err(|_| INVALID)?;
    Ok(RegisterPrivacyBootleLanternIssuerPolicyV1::new(policy).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_wallet_worker::public_setup_from_json;
    use norito::json::{Number, to_json, to_json_bounded};

    const PROTOCOL: &str = "iroha-bootle-lantern-anoncred-v1";
    const STEP: &str = "register_issuer_policy";

    fn params() -> Map {
        let blocks: Vec<Vec<u16>> = (0..8)
            .map(|row| (0..64).map(|column| row * 67 + column + 1).collect())
            .collect();
        norito::json!({
            "issuer_id_hex": ("ab".repeat(32)),
            "policy_id_hex": ("cd".repeat(32)),
            "issuer_parameter_id_hex": ("ef".repeat(32)),
            "first_column_blocks": (blocks),
            "required_disclosure_bitmap": 18,
            "allowed_values": [[], ["0000000000000000", "0001000000000000", "0100000000000000"], [], [], [], [], [], []]
        })
        .as_object().unwrap().clone()
    }

    fn policy(instruction: &InstructionBox) -> &BootleLanternIssuerPolicyV1 {
        &instruction
            .as_any()
            .downcast_ref::<RegisterPrivacyBootleLanternIssuerPolicyV1>()
            .unwrap()
            .policy
    }

    #[test]
    fn canonical_registration_binds_matrix_rules_and_both_digests() {
        let selected = params();
        let text = to_json(&Value::Object(selected.clone())).unwrap();
        let instruction = public_setup_from_json(PROTOCOL, STEP, &text, 369).unwrap();
        let wire = norito::to_bytes(&instruction).unwrap();
        let decoded = norito::decode_from_bytes::<InstructionBox>(&wire).unwrap();
        assert_eq!(norito::to_bytes(&decoded).unwrap(), wire);
        let origin = policy(&decoded);
        origin.validate_initial().unwrap();
        assert_eq!(origin.issuer_id, PrivacyIssuerIdV1::new([0xab; 32]));
        assert_eq!(origin.policy_id, PrivacyPolicyIdV1::new([0xcd; 32]));
        assert_eq!(
            origin.issuer_parameter_id,
            PrivacyParameterIdV1::new([0xef; 32])
        );
        assert_eq!(origin.epoch, 1);
        assert_eq!(
            origin.lifecycle,
            BootleLanternIssuerPolicyLifecycleV1::Active
        );
        let entries = &origin.issuer_public_matrix.entries;
        assert_eq!(entries.len(), 64);
        assert_eq!(entries[56].coefficients[0], 470);
        assert_eq!(entries[63].coefficients, entries[0].coefficients);
        assert_eq!(&entries[1].coefficients[..3], &[12_289 - 533, 470, 471]);
        assert_eq!(origin.required_disclosure_bitmap, 18);
        assert_eq!(
            origin.allowed_values[1].values[1].as_bytes(),
            &256_u64.to_le_bytes()
        );
        assert_eq!(
            origin.allowed_values[1].values[2].as_bytes(),
            &1_u64.to_le_bytes()
        );
        assert!(origin.allowed_values[4].values.is_empty());
        assert_eq!(
            origin.issuer_parameter_digest,
            origin.computed_issuer_parameter_digest().unwrap()
        );
        assert_eq!(
            origin.record_digest,
            origin.computed_record_digest().unwrap()
        );

        let mut changed = selected;
        changed.insert("required_disclosure_bitmap".into(), norito::json!(2));
        let rules = build(STEP, &changed).unwrap();
        assert_eq!(
            origin.issuer_parameter_digest,
            policy(&rules).issuer_parameter_digest
        );
        assert_ne!(origin.record_digest, policy(&rules).record_digest);
        changed.insert(
            "issuer_parameter_id_hex".into(),
            Value::String("fa".repeat(32)),
        );
        let parameter = build(STEP, &changed).unwrap();
        assert_ne!(
            policy(&rules).issuer_parameter_digest,
            policy(&parameter).issuer_parameter_digest
        );
        assert_ne!(
            policy(&rules).record_digest,
            policy(&parameter).record_digest
        );
    }

    #[test]
    fn maximal_public_selection_and_hex_reply_fit_command_19_limits() {
        let mut selected = params();
        let values: Vec<String> = (0_u64..32)
            .map(|value| hex::encode(value.to_le_bytes()))
            .collect();
        selected.insert(
            "first_column_blocks".into(),
            norito::json!(vec![vec![12_288_u16; 64]; 8]),
        );
        selected.insert("required_disclosure_bitmap".into(), norito::json!(255));
        selected.insert("allowed_values".into(), norito::json!(vec![values; 8]));
        let network = "11".repeat(32);
        let request = norito::json!({
            "network_id_hex": (network.as_str()), "protocol": PROTOCOL, "setup_step": STEP,
            "public_params": (Value::Object(selected.clone()))
        });
        to_json_bounded(&request, super::super::MAX_REQUEST).unwrap();
        let text = to_json(&Value::Object(selected)).unwrap();
        let instruction = public_setup_from_json(PROTOCOL, STEP, &text, 369).unwrap();
        let wire = norito::to_bytes(&instruction).unwrap();
        let response = norito::json!({"ok": true, "result": {
            "network_id_hex": (network.as_str()), "instruction_hex": (hex::encode(wire))
        }});
        to_json_bounded(&response, 128 * 1024).unwrap();
    }

    #[test]
    fn rejects_foreign_selectors_extra_fields_and_noncanonical_identities() {
        let selected = params();
        let text = to_json(&Value::Object(selected.clone())).unwrap();
        for (protocol, step) in [
            ("vega-existing-credential-zk-v1", STEP),
            ("bootle", STEP),
            (PROTOCOL, "register_policy"),
            (PROTOCOL, "rotate_issuer_policy"),
            (PROTOCOL, "revoke_issuer_policy"),
            (PROTOCOL, "bootstrap_pool"),
        ] {
            assert!(public_setup_from_json(protocol, step, &text, 369).is_err());
        }
        for name in [
            "epoch",
            "lifecycle",
            "issuer_public_matrix",
            "issuer_parameter_digest_hex",
            "record_digest_hex",
        ] {
            let mut bad = selected.clone();
            bad.insert(name.into(), Value::Null);
            assert!(build(STEP, &bad).is_err());
        }
        for name in selected.keys() {
            let mut bad = selected.clone();
            let value = bad.remove(name).unwrap();
            assert!(build(STEP, &bad).is_err());
            bad.insert("unexpected".into(), value);
            assert!(build(STEP, &bad).is_err());
            if name.ends_with("_hex") {
                for text in ["00".repeat(32), "AB".repeat(32), "ab".repeat(31)] {
                    let mut bad = selected.clone();
                    bad.insert(name.clone(), Value::String(text));
                    assert!(build(STEP, &bad).is_err());
                }
            }
        }
    }

    #[test]
    fn rejects_invalid_first_column_and_enforces_exact_density_floor() {
        let mut selected = params();
        for blocks in [
            norito::json!(vec![vec![1_u16; 64]; 7]),
            norito::json!(vec![vec![1_u16; 63]; 8]),
            norito::json!(vec![vec![0_u16; 64]; 8]),
            norito::json!(vec![vec![12_289_u16; 64]; 8]),
            norito::json!(vec![vec![65_537_u32; 64]; 8]),
            norito::json!(vec![vec![true; 64]; 8]),
        ] {
            selected.insert("first_column_blocks".into(), blocks);
            assert!(build(STEP, &selected).is_err());
        }
        let mut blocks = vec![vec![0_u16; 64]; 8];
        for row in &mut blocks[..4] {
            row.fill(1);
        }
        selected.insert("first_column_blocks".into(), norito::json!(blocks));
        assert!(build(STEP, &selected).is_ok());
        blocks[3][63] = 0;
        selected.insert("first_column_blocks".into(), norito::json!(blocks));
        assert!(build(STEP, &selected).is_err());
    }

    #[test]
    fn respects_optional_attributes_and_byte_order_without_coercion() {
        let mut selected = params();
        for bitmap in [
            Value::Bool(true),
            Value::Number(Number::F64(18.0)),
            norito::json!(274),
            norito::json!("18"),
            norito::json!(0),
        ] {
            selected.insert("required_disclosure_bitmap".into(), bitmap);
            assert!(build(STEP, &selected).is_err());
        }
        selected.insert(
            "allowed_values".into(),
            norito::json!([[], [], [], [], [], [], [], []]),
        );
        assert!(build(STEP, &selected).is_ok());
        selected.insert("required_disclosure_bitmap".into(), norito::json!(1));
        for values in [
            norito::json!([[], [], [], [], [], [], []]),
            norito::json!([null, [], [], [], [], [], [], []]),
            norito::json!([[1], [], [], [], [], [], [], []]),
            norito::json!([["0011"], [], [], [], [], [], [], []]),
            norito::json!([["ABABABABABABABAB"], [], [], [], [], [], [], []]),
            norito::json!([
                ["0100000000000000", "0001000000000000"],
                [],
                [],
                [],
                [],
                [],
                [],
                []
            ]),
            norito::json!([
                ["0100000000000000", "0100000000000000"],
                [],
                [],
                [],
                [],
                [],
                [],
                []
            ]),
            norito::json!([
                ((0_u64..33)
                    .map(|value| hex::encode(value.to_le_bytes()))
                    .collect::<Vec<_>>()),
                [],
                [],
                [],
                [],
                [],
                [],
                []
            ]),
        ] {
            selected.insert("allowed_values".into(), values);
            assert!(matches!(build(STEP, &selected), Err(INVALID)));
        }
    }
}
