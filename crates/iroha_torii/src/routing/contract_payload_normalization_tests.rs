use super::*;
use iroha_data_model::smart_contract::manifest::{
    EntryPointKind, EntrypointDescriptor, EntrypointParamDescriptor,
};
use iroha_data_model::{
    ValidationFail,
    nexus::{DataSpaceId, LaneCatalog, LaneConfig},
    query::error::QueryExecutionFail,
    smart_contract::{
        ContractAddress,
        entrypoint::{
            EntrypointArgumentFieldV1, EntrypointArgumentSchemaV1, EntrypointValueKindV1,
            EntrypointValueTypeNodeV1, EntrypointValueTypeV1,
        },
    },
};
const SIGNED_512_MAX: &str = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047";
const SIGNED_512_MIN: &str = "-6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042048";
const ABOVE_SIGNED_512_MAX: &str = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042048";
const BELOW_SIGNED_512_MIN: &str = "-6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042049";
fn checked_payload_account_id(seed: u8) -> AccountId {
    AccountId::new(
        super::checked_routing_fixture_keypair(
            seed,
            iroha_crypto::Algorithm::Ed25519,
            "contract payload test fixture",
        )
        .public_key()
        .clone(),
    )
}
fn scalar_argument_schema(name: &str, kind: EntrypointValueKindV1) -> EntrypointArgumentSchemaV1 {
    EntrypointArgumentSchemaV1 {
        fields: vec![EntrypointArgumentFieldV1 {
            name: name.to_owned(),
            ty: EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Leaf(kind)],
            },
        }],
    }
}
fn scalar_payload(name: &str, value: Value) -> IrohaJson {
    let mut object = Map::new();
    object.insert(name.to_owned(), value);
    IrohaJson::new(Value::Object(object))
}
fn int_descriptor() -> EntrypointDescriptor {
    EntrypointDescriptor {
        name: "create".to_owned(),
        kind: EntryPointKind::Kotoage,
        params: vec![EntrypointParamDescriptor {
            name: "amount".to_owned(),
            type_name: "int".to_owned(),
        }],
        argument_schema: Some(scalar_argument_schema("amount", EntrypointValueKindV1::Int)),
        return_type: None,
        return_schema: None,
        permission: Some("ExecuteContract".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }
}
fn bytes_descriptor() -> EntrypointDescriptor {
    EntrypointDescriptor {
        name: "create".to_owned(),
        kind: EntryPointKind::Kotoage,
        params: vec![EntrypointParamDescriptor {
            name: "alias_literal".to_owned(),
            type_name: "bytes".to_owned(),
        }],
        argument_schema: Some(scalar_argument_schema(
            "alias_literal",
            EntrypointValueKindV1::Blob,
        )),
        return_type: None,
        return_schema: None,
        permission: Some("ExecuteContract".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }
}
fn account_id_descriptor() -> EntrypointDescriptor {
    EntrypointDescriptor {
        name: "bind".to_owned(),
        kind: EntryPointKind::Kotoage,
        params: vec![EntrypointParamDescriptor {
            name: "controller".to_owned(),
            type_name: "AccountId".to_owned(),
        }],
        argument_schema: Some(scalar_argument_schema(
            "controller",
            EntrypointValueKindV1::AccountId,
        )),
        return_type: None,
        return_schema: None,
        permission: Some("ExecuteContract".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }
}
fn json_descriptor() -> EntrypointDescriptor {
    EntrypointDescriptor {
        name: "run".to_owned(),
        kind: EntryPointKind::Kotoage,
        params: vec![EntrypointParamDescriptor {
            name: "ev".to_owned(),
            type_name: "Json".to_owned(),
        }],
        argument_schema: Some(scalar_argument_schema("ev", EntrypointValueKindV1::Json)),
        return_type: None,
        return_schema: None,
        permission: Some("ExecuteContract".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }
}
fn expect_conversion(err: Error) -> String {
    match err {
        Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(message))) => {
            message
        }
        other => panic!("expected conversion error, got {other:?}"),
    }
}
#[test]
fn denied_contract_requests_skip_payload_normalization_and_record_decoding() {
    let descriptor = int_descriptor();
    let malformed_payload = IrohaJson::new(norito::json!({
        "amount": "+1"
    }));
    let normalization_attempted = std::cell::Cell::new(false);
    ivm::reset_argument_record_decode_count();
    let error = normalize_contract_payload_after_authorization(
        || Err("permission denied"),
        &descriptor,
        Some(&malformed_payload),
        |_| {
            normalization_attempted.set(true);
            "payload normalization failed"
        },
    )
    .unwrap_err();
    assert_eq!(error, "permission denied");
    assert!(!normalization_attempted.get());
    assert_eq!(ivm::argument_record_decode_count(), 0);
}
#[test]
fn normalize_contract_payload_is_permutation_invariant_and_compact() {
    let descriptor = json_descriptor();
    let first = IrohaJson::from_raw_json(
        r#" { "ev" : { "z" : "last", "a" : 1, "b" : [true, false] } } "#.to_owned(),
    )
    .unwrap();
    let permuted =
        IrohaJson::from_raw_json(r#"{"ev":{"b":[true,false],"a":1,"z":"last"}}"#.to_owned())
            .unwrap();
    let first = normalize_contract_payload(&descriptor, Some(&first))
        .unwrap()
        .unwrap();
    let permuted = normalize_contract_payload(&descriptor, Some(&permuted))
        .unwrap()
        .unwrap();
    assert_eq!(first, permuted);
    assert_eq!(first.get(), r#"{"ev":{"a":1,"b":[true,false],"z":"last"}}"#);
    assert_eq!(
        contract_payload_digest_hex(Some(&first)),
        contract_payload_digest_hex(Some(&permuted)),
    );
    let schema = descriptor.argument_schema.as_ref().unwrap();
    assert_eq!(
        ivm::encode_argument_record_from_json(schema, &first).unwrap(),
        ivm::encode_argument_record_from_json(schema, &permuted).unwrap(),
    );
}
#[test]
fn json_payload_constructor_rejects_duplicate_keys_and_trailing_tokens() {
    for (label, raw) in [
        ("duplicate root", r#"{"ev":{},"ev":{"a":1}}"#),
        ("duplicate nested", r#"{"ev":{"a":1,"a":2}}"#),
        ("trailing object", r#"{"ev":{"a":1}} {}"#),
        ("trailing scalar", r#"{"ev":{"a":1}} true"#),
    ] {
        assert!(IrohaJson::from_raw_json(raw.to_owned()).is_err(), "{label}");
    }
}
#[test]
fn normalize_contract_payload_canonicalizes_exact_numeric_endpoints_and_rejects_malformed_numbers()
{
    let descriptor = json_descriptor();
    let payload = IrohaJson::from_raw_json(
            r#"{"ev":{"negative_zero":-0,"max_u64":18446744073709551615,"min_i64":-9223372036854775808,"one_exp":1e0}}"#
                .to_owned(),
        )
        .unwrap();
    let normalized = normalize_contract_payload(&descriptor, Some(&payload))
        .unwrap()
        .unwrap();
    assert_eq!(
        normalized.get(),
        r#"{"ev":{"max_u64":18446744073709551615,"min_i64":-9223372036854775808,"negative_zero":-0.0,"one_exp":1.0}}"#
    );
    for raw in [
        r#"{"ev":{"n":01}}"#,
        r#"{"ev":{"n":+1}}"#,
        r#"{"ev":{"n":1.}}"#,
        r#"{"ev":{"n":1e}}"#,
        r#"{"ev":{"n":1e9999}}"#,
        r#"{"ev":{"n":NaN}}"#,
        r#"{"ev":{"n":Infinity}}"#,
    ] {
        assert!(IrohaJson::from_raw_json(raw.to_owned()).is_err());
    }
}
#[test]
fn normalize_contract_payload_accepts_wide_and_endpoint_int_values() {
    let descriptor = int_descriptor();
    for value in [
        "10",
        "9223372036854775808",
        "-9223372036854775809",
        SIGNED_512_MAX,
        SIGNED_512_MIN,
    ] {
        let payload = scalar_payload("amount", Value::from(value));
        let normalized = normalize_contract_payload(&descriptor, Some(&payload))
            .unwrap_or_else(|error| panic!("canonical int `{value}` rejected: {error}"))
            .unwrap();
        assert_eq!(normalized, payload);
    }
}
#[test]
fn normalize_contract_payload_rejects_noncanonical_int_boundaries() {
    let descriptor = int_descriptor();
    for value in [
        "",
        "+1",
        "01",
        "-0",
        " 1",
        "1 ",
        "1_0",
        "１２",
        ABOVE_SIGNED_512_MAX,
        BELOW_SIGNED_512_MIN,
    ] {
        let payload = scalar_payload("amount", Value::from(value));
        let error = match normalize_contract_payload(&descriptor, Some(&payload)) {
            Ok(_) => panic!("noncanonical int `{value}` was accepted"),
            Err(error) => error,
        };
        assert!(expect_conversion(error).contains("exact argument schema"));
    }
    let number_payload = scalar_payload("amount", Value::from(10_u64));
    let error = normalize_contract_payload(&descriptor, Some(&number_payload)).unwrap_err();
    assert!(expect_conversion(error).contains("exact argument schema"));
}
#[test]
fn normalize_contract_payload_requires_canonical_lowercase_hex_bytes() {
    let descriptor = bytes_descriptor();
    let canonical = format!("0x{}", hex::encode("banking@centralbank"));
    let payload = scalar_payload("alias_literal", Value::from(canonical.clone()));
    let normalized = normalize_contract_payload(&descriptor, Some(&payload))
        .unwrap()
        .unwrap();
    assert_eq!(normalized, payload);
    for invalid in [
        "banking@centralbank",
        canonical.trim_start_matches("0x"),
        "0X00",
        "0x0",
        "0xAB",
        "0xgg",
    ] {
        let payload = scalar_payload("alias_literal", Value::from(invalid));
        let error = match normalize_contract_payload(&descriptor, Some(&payload)) {
            Ok(_) => panic!("noncanonical blob `{invalid}` was accepted"),
            Err(error) => error,
        };
        assert!(expect_conversion(error).contains("exact argument schema"));
    }
}
#[test]
fn normalize_contract_call_metadata_for_bytecode_preserves_canonical_zk_ivm_payload() {
    let code = ivm::KotodamaCompiler::new()
        .compile_source(
            r#"
seiyaku ZkIvmPayloadNormalizeTest {
  kotoage fn burn_and_record(
    AccountId sender,
    AssetDefinitionId settlement_asset,
    int amount,
    bytes record_instruction
  ) authorize("CanEnactGovernance") {}
}
"#,
        )
        .unwrap();
    let sender = checked_payload_account_id(0xec).to_string();
    let settlement_asset =
        test_asset_definition_literal_from_hex("550e8400e29b41d4a7164466554400aa");
    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().unwrap(),
        IrohaJson::new("burn_and_record"),
    );
    let mut request_payload = Map::new();
    request_payload.insert("sender".into(), Value::from(sender.clone()));
    request_payload.insert(
        "settlement_asset".into(),
        Value::from(settlement_asset.clone()),
    );
    request_payload.insert("amount".into(), Value::from("25000000000000000"));
    request_payload.insert("record_instruction".into(), Value::from("0xaabbcc"));
    metadata.insert(
        "contract_payload".parse().unwrap(),
        IrohaJson::new(Value::Object(request_payload)),
    );
    normalize_contract_call_metadata_for_bytecode(&mut metadata, &code).unwrap();
    let payload = metadata.get("contract_payload").unwrap();
    let value = json::parse_value(payload.get()).unwrap();
    let mut expected = Map::new();
    expected.insert("sender".into(), Value::from(sender));
    expected.insert("settlement_asset".into(), Value::from(settlement_asset));
    expected.insert("amount".into(), Value::from("25000000000000000"));
    expected.insert("record_instruction".into(), Value::from("0xaabbcc"));
    assert_eq!(value, Value::Object(expected));
}
#[test]
fn normalize_contract_payload_accepts_only_canonical_account_ids_for_account_id_fields() {
    let descriptor = account_id_descriptor();
    let authority = checked_payload_account_id(0xed);
    let payload = scalar_payload("controller", Value::from(authority.to_string()));
    let normalized = normalize_contract_payload(&descriptor, Some(&payload))
        .unwrap()
        .unwrap();
    assert_eq!(normalized, payload);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        7,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let payload = scalar_payload("controller", Value::from(contract_address.to_string()));
    let error = normalize_contract_payload(&descriptor, Some(&payload)).unwrap_err();
    assert!(expect_conversion(error).contains("exact argument schema"));
}
#[test]
fn normalize_contract_payload_rejects_parameterized_manifest_without_argument_schema() {
    let mut descriptor = int_descriptor();
    descriptor.argument_schema = None;
    let payload = scalar_payload("amount", Value::from("10"));
    let error = normalize_contract_payload(&descriptor, Some(&payload)).unwrap_err();
    assert!(expect_conversion(error).contains("missing its canonical argument schema"));
}
#[test]
fn normalize_contract_payload_preserves_named_single_json_parameter() {
    let descriptor = json_descriptor();
    let payload = IrohaJson::new(norito::json!({
        "ev": {
            "action": "finalize",
            "source_dataspace": "cbuae"
        }
    }));
    let normalized = normalize_contract_payload(&descriptor, Some(&payload))
        .unwrap()
        .unwrap();
    let value = json::parse_value(normalized.get()).unwrap();
    assert_eq!(
        value,
        norito::json!({
            "ev": {
                "action": "finalize",
                "source_dataspace": "cbuae"
            }
        })
    );
}
#[test]
fn normalize_contract_payload_rejects_direct_single_json_parameter() {
    let descriptor = json_descriptor();
    let payload = IrohaJson::new(norito::json!({
        "action": "finalize",
        "source_dataspace": "cbuae"
    }));
    let error = normalize_contract_payload(&descriptor, Some(&payload)).unwrap_err();
    assert!(expect_conversion(error).contains("exact argument schema"));
}
