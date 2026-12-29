use core::str::FromStr;

use iroha_primitives::json::Json;

use super::*;

fn params_with_gas_limit(payload: Option<Json>) -> Parameters {
    let mut params = Parameters::default();
    if let Some(payload) = payload {
        let name = iroha_data_model::name::Name::from_str("ivm_gas_limit_per_block")
            .expect("constant parameter name is valid");
        let id = CustomParameterId::new(name);
        let custom = iroha_data_model::parameter::CustomParameter::new(id, payload);
        params.set_parameter(iroha_data_model::parameter::Parameter::Custom(custom));
    }
    params
}

#[test]
fn positive_custom_value_overrides_default() {
    let params = params_with_gas_limit(Some(Json::new(2_500_000_u64)));
    assert_eq!(gas_limit_from_parameters(&params), 2_500_000_u64);
}

#[test]
fn zero_value_falls_back_to_default() {
    let params = params_with_gas_limit(Some(Json::new(0_u64)));
    assert_eq!(
        gas_limit_from_parameters(&params),
        DEFAULT_GAS_LIMIT_PER_BLOCK
    );
}

#[test]
fn invalid_payload_falls_back_to_default() {
    let params = params_with_gas_limit(Some(Json::new("not-a-number")));
    assert_eq!(
        gas_limit_from_parameters(&params),
        DEFAULT_GAS_LIMIT_PER_BLOCK
    );
}

#[test]
fn npos_parameters_absent_when_custom_missing() {
    let params = Parameters::default();
    assert!(sumeragi_npos_parameters_from_parameters(&params).is_none());
}

#[test]
fn npos_parameters_roundtrip() {
    let mut params = Parameters::default();
    let expected = SumeragiNposParameters::default();
    params.set_parameter(Parameter::Custom(expected.clone().into_custom_parameter()));

    let decoded =
        sumeragi_npos_parameters_from_parameters(&params).expect("decode npos parameters");
    assert_eq!(decoded, expected);
}

#[test]
fn npos_parameters_invalid_payload_is_ignored() {
    let mut params = Parameters::default();
    let bad_payload = Json::new(norito::json!({ "unexpected": "shape" }));
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        bad_payload,
    );
    params.set_parameter(Parameter::Custom(custom));

    assert!(sumeragi_npos_parameters_from_parameters(&params).is_none());
}

#[test]
fn npos_parameters_string_wrapped_payload_is_rejected() {
    let mut params = Parameters::default();
    let expected = SumeragiNposParameters::default();
    let legacy_json = norito::json::to_json(&expected).expect("serialize npos parameters to json");
    let legacy_payload = Json::new(legacy_json);
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        legacy_payload,
    );
    params.set_parameter(Parameter::Custom(custom));

    assert!(
        sumeragi_npos_parameters_from_parameters(&params).is_none(),
        "string-wrapped compatibility payload must be rejected"
    );
}

#[test]
fn npos_parameters_numeric_string_payload_is_rejected() {
    let mut params = Parameters::default();
    let expected = SumeragiNposParameters::default();
    let mut legacy_value =
        norito::json::to_value(&expected).expect("serialize npos parameters to json value");
    let map = legacy_value
        .as_object_mut()
        .expect("npos parameters should serialize as object");

    for key in [
        "vrf_commit_window_blocks",
        "vrf_reveal_window_blocks",
        "max_validators",
        "max_nominator_concentration_pct",
        "seat_band_pct",
        "max_entity_correlation_pct",
        "finality_margin_blocks",
        "evidence_horizon_blocks",
        "activation_lag_blocks",
        "slashing_delay_blocks",
        "epoch_length_blocks",
    ] {
        let value = map
            .get_mut(key)
            .unwrap_or_else(|| panic!("missing `{key}` in serialized npos payload"));
        let number = value
            .as_u64()
            .unwrap_or_else(|| panic!("`{key}` should serialize as number"));
        *value = norito::json::Value::String(number.to_string());
    }

    let legacy_payload =
        Json::from_norito_value_ref(&legacy_value).expect("serialize compatibility payload");
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        legacy_payload,
    );
    params.set_parameter(Parameter::Custom(custom));

    assert!(
        sumeragi_npos_parameters_from_parameters(&params).is_none(),
        "numeric-string compatibility payload must be rejected"
    );
}

#[test]
fn npos_parameters_epoch_seed_hex_string_payload_is_decoded() {
    let mut params = Parameters::default();
    let expected = SumeragiNposParameters::default();
    let mut legacy_value =
        norito::json::to_value(&expected).expect("serialize npos parameters to json value");
    let map = legacy_value
        .as_object_mut()
        .expect("npos parameters should serialize as object");
    map.insert(
        "epoch_seed".to_owned(),
        norito::json::Value::String(
            expected
                .epoch_seed()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ),
    );

    let legacy_payload =
        Json::from_norito_value_ref(&legacy_value).expect("serialize compatibility payload");
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        legacy_payload,
    );
    params.set_parameter(Parameter::Custom(custom));

    let decoded = sumeragi_npos_parameters_from_parameters(&params)
        .expect("decode npos parameters from hex epoch seed payload");
    assert_eq!(decoded, expected);
}

#[test]
fn npos_parameters_epoch_seed_nested_quotes_payload_is_rejected() {
    let mut params = Parameters::default();
    let expected = SumeragiNposParameters::default();
    let mut legacy_value =
        norito::json::to_value(&expected).expect("serialize npos parameters to json value");
    let map = legacy_value
        .as_object_mut()
        .expect("npos parameters should serialize as object");
    map.insert(
        "epoch_seed".to_owned(),
        norito::json::Value::String(format!(
            "\"{}\"",
            expected
                .epoch_seed()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )),
    );

    let legacy_payload =
        Json::from_norito_value_ref(&legacy_value).expect("serialize compatibility payload");
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        legacy_payload,
    );
    params.set_parameter(Parameter::Custom(custom));

    assert!(
        sumeragi_npos_parameters_from_parameters(&params).is_none(),
        "nested-quoted compatibility payload must be rejected"
    );
}

#[test]
fn npos_parameters_reject_retired_fields_and_zero_seed() {
    let mut params = Parameters::default();
    let payload = r#"{"epoch_seed":"0000000000000000000000000000000000000000000000000000000000000000","k_aggregators":3,"redundant_send_r":3,"vrf_commit_window_blocks":100,"vrf_reveal_window_blocks":40,"max_validators":128,"min_self_bond":1000,"min_nomination_bond":1,"max_nominator_concentration_pct":25,"seat_band_pct":5,"max_entity_correlation_pct":25,"finality_margin_blocks":8,"evidence_horizon_blocks":7200,"activation_lag_blocks":1,"slashing_delay_blocks":259200,"epoch_length_blocks":3600}"#;
    let custom = iroha_data_model::parameter::CustomParameter::new(
        SumeragiNposParameters::parameter_id(),
        payload
            .parse::<Json>()
            .expect("fixture payload should be valid json"),
    );
    params.set_parameter(Parameter::Custom(custom));
    assert!(
        sumeragi_npos_parameters_from_parameters(&params).is_none(),
        "retired collector fields and an all-zero seed must fail closed"
    );
}
