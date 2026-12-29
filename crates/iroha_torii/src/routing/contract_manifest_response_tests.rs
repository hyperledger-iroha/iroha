use super::*;
use iroha_data_model::smart_contract::entrypoint::{
    EntrypointArgumentFieldV1, EntrypointArgumentSchemaV1, EntrypointValueKindV1,
    EntrypointValueTypeNodeV1, EntrypointValueTypeV1,
};
use iroha_data_model::smart_contract::manifest::{
    AccessSetHints, ContractErrorCodeDescriptor, ContractManifest, DynamicAccessHint,
    EntryPointKind, EntrypointDescriptor, EntrypointParamDescriptor, KotobaTranslation,
    KotobaTranslationEntry, StateDescriptor,
};
#[test]
fn response_serializes_the_complete_canonical_manifest() {
    let expected_manifest = ContractManifest {
        seiyaku_name: Some("Treasury".to_owned()),
        code_hash: Some(Hash::new(b"complete-code")),
        abi_hash: Some(Hash::new(b"complete-abi")),
        compiler_fingerprint: Some("kotodama-rust-v1".to_owned()),
        features_bitmap: Some(0),
        access_set_hints: Some(AccessSetHints {
            read_keys: vec!["state:Balances".to_owned()],
            write_keys: vec!["state:Balances".to_owned()],
            dynamic_reads: vec![DynamicAccessHint {
                base_key: "state:Balances".to_owned(),
                key_type: "AccountId".to_owned(),
                bound_kind: "take".to_owned(),
                max_keys: 64,
            }],
            dynamic_writes: Vec::new(),
        }),
        entrypoints: Some(vec![EntrypointDescriptor {
            name: "transfer".to_owned(),
            kind: EntryPointKind::Kotoage,
            params: vec![EntrypointParamDescriptor {
                name: "amount".to_owned(),
                type_name: "quantity".to_owned(),
            }],
            argument_schema: Some(EntrypointArgumentSchemaV1 {
                fields: vec![EntrypointArgumentFieldV1 {
                    name: "amount".to_owned(),
                    ty: EntrypointValueTypeV1 {
                        nodes: vec![EntrypointValueTypeNodeV1::Leaf(
                            EntrypointValueKindV1::Quantity,
                        )],
                    },
                }],
            }),
            return_type: Some("int".to_owned()),
            return_schema: Some(EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Int)],
            }),
            permission: Some("TreasuryTransfer".to_owned()),
            read_keys: vec!["state:Balances".to_owned()],
            write_keys: vec!["state:Balances".to_owned()],
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
        }]),
        states: Some(vec![StateDescriptor {
            name: "Balances".to_owned(),
            type_name: "StateMap<AccountId, quantity>".to_owned(),
        }]),
        error_codes: Some(vec![ContractErrorCodeDescriptor {
            namespace: "TreasuryError".to_owned(),
            name: "InsufficientFunds".to_owned(),
            code: 7,
        }]),
        kotoba: Some(vec![KotobaTranslationEntry {
            msg_id: "insufficient_funds".to_owned(),
            translations: vec![KotobaTranslation {
                lang: "ja".to_owned(),
                text: "残高不足".to_owned(),
            }],
        }]),
        provenance: None,
    };
    let body = contract_manifest_response_body(&expected_manifest).unwrap();
    let value = norito::json::parse_value(&body).unwrap();
    assert_eq!(
        value.get("code_hash").and_then(Value::as_str),
        expected_manifest
            .code_hash
            .as_ref()
            .map(|hash| hex::encode(hash.as_ref()))
            .as_deref()
    );
    assert_eq!(
        value.get("abi_hash").and_then(Value::as_str),
        expected_manifest
            .abi_hash
            .as_ref()
            .map(|hash| hex::encode(hash.as_ref()))
            .as_deref()
    );
    assert!(value.get("code_bytes").is_none());
    let manifest_value = value.get("manifest").cloned().unwrap();
    let decoded: ContractManifest = norito::json::from_value(manifest_value).unwrap();
    assert_eq!(decoded, expected_manifest);
    let manifest = value
        .get("manifest")
        .and_then(norito::json::Value::as_object)
        .unwrap();
    assert_eq!(
        manifest.get("seiyaku_name").and_then(Value::as_str),
        Some("Treasury")
    );
    assert!(manifest.get("contract_name").is_none());
    for field in [
        "code_hash",
        "abi_hash",
        "compiler_fingerprint",
        "features_bitmap",
        "access_set_hints",
        "entrypoints",
        "states",
        "error_codes",
        "kotoba",
        "provenance",
    ] {
        assert!(manifest.contains_key(field));
    }
    let entrypoint = manifest
        .get("entrypoints")
        .and_then(Value::as_array)
        .and_then(|entrypoints| entrypoints.first())
        .and_then(Value::as_object)
        .unwrap();
    for field in [
        "name",
        "kind",
        "params",
        "argument_schema",
        "return_type",
        "return_schema",
        "permission",
        "read_keys",
        "write_keys",
        "access_hints_complete",
        "access_hints_skipped",
        "triggers",
    ] {
        assert!(entrypoint.contains_key(field));
    }
}
