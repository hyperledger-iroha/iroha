use super::*;
use base64::Engine as _;
use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
use ivm::pointer_abi::PointerType;
use std::collections::BTreeMap;
use std::sync::Arc;
fn make_tlv(pointer_type: PointerType, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(7 + payload.len() + 32);
    bytes.extend_from_slice(&(pointer_type as u16).to_be_bytes());
    bytes.push(1);
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(payload);
    let digest: [u8; 32] = iroha_crypto::Hash::new(payload).into();
    bytes.extend_from_slice(&digest);
    bytes
}
fn make_state_record(
    ty: &ivm::EmbeddedStateType,
    atoms: Vec<ivm::state_value::StateValueAtomV1>,
) -> Vec<u8> {
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let schema = contract_state_value_schema(ty).unwrap();
    assert!(schema.validate_atoms(&atoms));
    let schema_payload = norito::to_bytes(&schema).unwrap();
    let record = ivm::state_value::StateValueRecordV1 {
        schema_hash: ivm::state_value::state_value_schema_hash_v1(&schema_payload),
        atoms,
    };
    norito::to_bytes(&record).unwrap()
}
fn make_unchecked_state_record(
    ty: &ivm::EmbeddedStateType,
    atoms: Vec<ivm::state_value::StateValueAtomV1>,
) -> Vec<u8> {
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let schema = contract_state_value_schema(ty).unwrap();
    let schema_payload = norito::to_bytes(&schema).unwrap();
    let record = ivm::state_value::StateValueRecordV1 {
        schema_hash: ivm::state_value::state_value_schema_hash_v1(&schema_payload),
        atoms,
    };
    norito::to_bytes(&record).unwrap()
}
fn nested_bool_list_fixture(
    levels: usize,
) -> (
    ivm::EmbeddedStateType,
    Vec<ivm::state_value::StateValueAtomV1>,
) {
    let mut ty = ivm::EmbeddedStateType::Bool;
    let mut atoms = vec![ivm::state_value::StateValueAtomV1::Bool(true)];
    for _ in 0..levels {
        ty = ivm::EmbeddedStateType::List {
            element: Box::new(ty),
            capacity: 1,
        };
        atoms = vec![ivm::state_value::StateValueAtomV1::List(vec![atoms])];
    }
    (ty, atoms)
}
#[test]
fn contract_state_response_accepts_its_exact_json_depth_boundary_on_a_small_stack() {
    std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let levels = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 4;
                let (ty, atoms) = nested_bool_list_fixture(levels);
                let record = make_state_record(&ty, atoms);
                let projected = decode_contract_state_scalar_json(&record, &ty)
                    .unwrap();
                let expected = format!("{}true{}", "[".repeat(levels), "]".repeat(levels));
                assert_eq!(projected.get(), &expected);
                let dto = ContractStateResponse {
                    contract_address: None,
                    contract_alias: None,
                    path: Some("deep".to_owned()),
                    paths: None,
                    prefix: None,
                    entries: vec![ContractStateEntry {
                        path: "deep".to_owned(),
                        found: true,
                        value_b64: None,
                        value_len: None,
                        value_json: Some(projected),
                    }],
                    offset: 0,
                    limit: 1,
                    next_offset: None,
                };
                let serialized =
                    norito::json::to_json(&dto).unwrap();
                assert!(
                    serialized.contains(&format!("\"value_json\":{expected}")));
                norito::json::validate_json(&serialized)
                    .unwrap();
                let response = JsonBody(dto).into_response();
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok()),
                    Some("application/json")
                );
                let over_limit_levels = levels + 1;
                let (ty, atoms) = nested_bool_list_fixture(over_limit_levels);
                let record = make_state_record(&ty, atoms);
                let limit = norito::json::MAX_JSON_VALUE_NESTING_DEPTH;
                assert_eq!(
                    decode_contract_state_scalar_json(&record, &ty)
                        .unwrap_err(),
                    format!(
                        "projected contract state JSON is invalid: JSON value nesting depth {} exceeds limit {limit}",
                        limit + 1
                    )
                );
            })
            .unwrap()
            .join()
            .unwrap();
}
#[test]
fn contract_state_projection_cleans_up_a_deep_value_before_a_malformed_later_sibling() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let (deep_ty, mut atoms) =
                nested_bool_list_fixture(ivm::state_value::MAX_STATE_VALUE_NODES - 3);
            let ty = ivm::EmbeddedStateType::Struct {
                name: "DeepThenInvalid".to_owned(),
                fields: vec![
                    ivm::EmbeddedStateFieldDescriptor {
                        name: "deep".to_owned(),
                        ty: deep_ty,
                    },
                    ivm::EmbeddedStateFieldDescriptor {
                        name: "invalid".to_owned(),
                        ty: ivm::EmbeddedStateType::Int,
                    },
                ],
            };
            atoms.push(ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                PointerType::Blob,
                b"not-an-int",
            )));
            let record = make_state_record(&ty, atoms);
            let error = decode_contract_state_scalar_json(&record, &ty).unwrap_err();
            assert!(error.contains("decode int"));
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn contract_state_scalar_rejects_trailing_atoms() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let ty = ivm::EmbeddedStateType::Bool;
            let atoms = vec![
                ivm::state_value::StateValueAtomV1::Bool(true),
                ivm::state_value::StateValueAtomV1::Bool(false),
            ];
            let record = make_unchecked_state_record(&ty, atoms);
            let error = decode_contract_state_scalar_json(&record, &ty).unwrap_err();
            assert!(error.contains("trailing atoms"));
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn contract_state_native_json_leaf_accepts_the_json_depth_boundary_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let levels = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 4;
            let raw = format!("{}true{}", "[".repeat(levels), "]".repeat(levels));
            let embedded = IrohaJson::from_raw_json(raw.clone()).unwrap();
            let payload = norito::to_bytes(&embedded).unwrap();
            let ty = ivm::EmbeddedStateType::Json;
            let record = make_state_record(
                &ty,
                vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                    PointerType::Json,
                    &payload,
                ))],
            );
            let decoded = decode_contract_state_scalar_json(&record, &ty).unwrap();
            assert_eq!(decoded.get(), &raw);
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn contract_state_projection_enforces_combined_outer_and_native_json_depth() {
    std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| {
                let ty = ivm::EmbeddedStateType::Struct {
                    name: "NativeJsonEnvelope".to_owned(),
                    fields: vec![ivm::EmbeddedStateFieldDescriptor {
                        name: "payload".to_owned(),
                        ty: ivm::EmbeddedStateType::Json,
                    }],
                };
                let project = |levels: usize| {
                    let raw = format!("{}true{}", "[".repeat(levels), "]".repeat(levels));
                    let embedded = IrohaJson::from_raw_json(raw.clone())
                        .unwrap();
                    let payload =
                        norito::to_bytes(&embedded).unwrap();
                    let record = make_state_record(
                        &ty,
                        vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                            PointerType::Json,
                            &payload,
                        ))],
                    );
                    (raw, decode_contract_state_scalar_json(&record, &ty))
                };
                let boundary_levels = norito::json::MAX_JSON_VALUE_NESTING_DEPTH - 5;
                let (boundary_raw, boundary) = project(boundary_levels);
                assert_eq!(
                    boundary
                        .unwrap()
                        .get(),
                    &format!("{{\"payload\":{boundary_raw}}}")
                );
                let over_limit_levels = boundary_levels + 1;
                let (_, over_limit) = project(over_limit_levels);
                let limit = norito::json::MAX_JSON_VALUE_NESTING_DEPTH;
                assert_eq!(
                    over_limit.unwrap_err(),
                    format!(
                        "projected contract state JSON is invalid: JSON value nesting depth {} exceeds limit {limit}",
                        limit + 1
                    )
                );
            })
            .unwrap()
            .join()
            .unwrap();
}
#[test]
fn contract_state_flat_projection_preserves_aggregate_shapes_and_canonical_field_order() {
    use ivm::state_value::StateValueAtomV1 as Atom;
    let ty = ivm::EmbeddedStateType::Struct {
        name: "AggregateProjection".to_owned(),
        fields: vec![
            ivm::EmbeddedStateFieldDescriptor {
                name: "z_tuple".to_owned(),
                ty: ivm::EmbeddedStateType::Tuple(vec![
                    ivm::EmbeddedStateType::Bool,
                    ivm::EmbeddedStateType::Option(Box::new(ivm::EmbeddedStateType::Bool)),
                    ivm::EmbeddedStateType::Result {
                        ok: Box::new(ivm::EmbeddedStateType::Bool),
                        err: Box::new(ivm::EmbeddedStateType::Bool),
                    },
                ]),
            },
            ivm::EmbeddedStateFieldDescriptor {
                name: "a_list".to_owned(),
                ty: ivm::EmbeddedStateType::List {
                    element: Box::new(ivm::EmbeddedStateType::Bool),
                    capacity: 2,
                },
            },
        ],
    };
    let record = make_state_record(
        &ty,
        vec![
            Atom::Bool(true),
            Atom::Tag(false),
            Atom::Tag(true),
            Atom::Bool(false),
            Atom::List(vec![vec![Atom::Bool(true)], vec![Atom::Bool(false)]]),
        ],
    );
    let projected = decode_contract_state_scalar_json(&record, &ty).unwrap();
    assert_eq!(
        projected.get(),
        "{\"a_list\":[true,false],\"z_tuple\":[true,null,{\"ok\":false}]}"
    );
}
fn scoped_state_key(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    logical_path: &str,
) -> StatePath {
    let digest = hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
    let scoped = format!("sc/{digest}/{logical_path}");
    StatePath::from_str(&scoped).unwrap()
}
#[tokio::test]
async fn contract_state_prefix_empty_on_blank_state() {
    let state = Arc::new(CoreState::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let query = ContractStateQuery {
        prefix: Some("alpha".to_string()),
        ..Default::default()
    };
    let JsonBody(response) = handle_get_contract_state(state, NoritoQuery(query))
        .await
        .unwrap();
    assert_eq!(response.prefix.as_deref(), Some("alpha"));
    assert!(response.entries.is_empty());
    assert_eq!(response.offset, 0);
    assert_eq!(response.next_offset, None);
}
#[tokio::test]
async fn contract_state_exact_path_can_scope_by_contract_address() {
    let contract_address: iroha_data_model::smart_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .unwrap();
    let mut world = World::default();
    world.smart_contract_state_mut_for_testing().insert(
        scoped_state_key(&contract_address, "market/by-id/mkt-1/state"),
        make_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&"open".to_owned()).unwrap(),
        ),
    );
    let state = Arc::new(CoreState::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let query = ContractStateQuery {
        contract_address: Some(contract_address.to_string()),
        path: Some("market/by-id/mkt-1/state".to_owned()),
        ..Default::default()
    };
    let JsonBody(response) = handle_get_contract_state(state, NoritoQuery(query))
        .await
        .unwrap();
    assert_eq!(
        response.contract_address.as_deref(),
        Some(contract_address.to_string().as_str())
    );
    assert_eq!(response.entries.len(), 1);
    assert_eq!(response.entries[0].path, "market/by-id/mkt-1/state");
    assert!(response.entries[0].found);
}
#[tokio::test]
async fn contract_state_prefix_can_scope_by_contract_address() {
    let contract_address: iroha_data_model::smart_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .unwrap();
    let mut world = World::default();
    world.smart_contract_state_mut_for_testing().insert(
        scoped_state_key(&contract_address, "market/by-id/mkt-1/meta"),
        make_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&"meta".to_owned()).unwrap(),
        ),
    );
    world.smart_contract_state_mut_for_testing().insert(
        scoped_state_key(&contract_address, "market/by-id/mkt-1/state"),
        make_tlv(
            PointerType::NoritoBytes,
            &norito::to_bytes(&"open".to_owned()).unwrap(),
        ),
    );
    let state = Arc::new(CoreState::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let query = ContractStateQuery {
        contract_address: Some(contract_address.to_string()),
        prefix: Some("market/by-id/mkt-1".to_owned()),
        ..Default::default()
    };
    let JsonBody(response) = handle_get_contract_state(state, NoritoQuery(query))
        .await
        .unwrap();
    let paths = response
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec!["market/by-id/mkt-1/meta", "market/by-id/mkt-1/state"]
    );
}
#[tokio::test]
async fn contract_state_query_uses_state_path_not_business_name_limits() {
    let logical_path = format!("map/{}", "a".repeat(300));
    let state_path = StatePath::from_str(&logical_path).unwrap();
    assert!(Name::from_str(&logical_path).is_err());
    let mut world = World::default();
    world
        .smart_contract_state_mut_for_testing()
        .insert(state_path, vec![0x5a]);
    let state = Arc::new(CoreState::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let JsonBody(response) = handle_get_contract_state(
        state,
        NoritoQuery(ContractStateQuery {
            path: Some(logical_path.clone()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.entries.len(), 1);
    assert_eq!(response.entries[0].path, logical_path);
    assert!(response.entries[0].found);
    assert_eq!(response.entries[0].value_len, Some(1));
}
#[test]
fn decode_contract_state_scalar_json_returns_lossless_strings_for_ints() {
    use ivm::state_value::StateValueAtomV1;
    let ty = ivm::EmbeddedStateType::Int;
    let value = "922337203685477500012345678901234567890"
        .parse::<iroha_primitives::bigint::BigInt>()
        .unwrap();
    let frame = iroha_primitives::numeric_abi::IntValueV1::try_new(value)
        .unwrap()
        .encode_frame()
        .unwrap();
    let encoded = make_state_record(
        &ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Int,
            &frame,
        ))],
    );
    let decoded = decode_contract_state_scalar_json(&encoded, &ty).unwrap();
    assert_eq!(decoded.get(), "\"922337203685477500012345678901234567890\"");
}
#[test]
fn decode_contract_state_scalar_json_consumes_raw_persisted_records_not_transport_tlvs() {
    let ty = ivm::EmbeddedStateType::Bool;
    let persisted = make_state_record(&ty, vec![ivm::state_value::StateValueAtomV1::Bool(true)]);
    assert_eq!(
        decode_contract_state_scalar_json(&persisted, &ty).unwrap(),
        IrohaJson::from_raw_json("true".to_owned()).unwrap()
    );
    let transport = make_tlv(PointerType::NoritoBytes, &persisted);
    let error = decode_contract_state_scalar_json(&transport, &ty).unwrap_err();
    assert!(error.contains("decode durable state record"));
}
#[test]
fn decode_contract_state_scalar_json_preserves_exact_decimal_and_quantity_values() {
    use iroha_primitives::{
        numeric::{Numeric, Quantity},
        numeric_abi::{DecimalValueV1, QuantityValueV1},
    };
    use ivm::state_value::StateValueAtomV1;
    let decimal_text = "-123456789012345678901234567890.1234567890123456789";
    let decimal = DecimalValueV1::try_from_numeric(decimal_text.parse::<Numeric>().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let decimal_ty = ivm::EmbeddedStateType::Decimal;
    let decimal_record = make_state_record(
        &decimal_ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Decimal,
            &decimal,
        ))],
    );
    assert_eq!(
        decode_contract_state_scalar_json(&decimal_record, &decimal_ty)
            .unwrap()
            .get(),
        &format!("\"{decimal_text}\"")
    );
    let quantity_text = "987654321098765432109876543210.000000000000000001";
    let quantity = quantity_text.parse::<Quantity>().unwrap();
    let quantity = QuantityValueV1::new(quantity).encode_frame().unwrap();
    let quantity_ty = ivm::EmbeddedStateType::Quantity;
    let quantity_record = make_state_record(
        &quantity_ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Quantity,
            &quantity,
        ))],
    );
    assert_eq!(
        decode_contract_state_scalar_json(&quantity_record, &quantity_ty)
            .unwrap()
            .get(),
        &format!("\"{quantity_text}\"")
    );
}
#[test]
fn decode_contract_state_scalar_json_rejects_malformed_numeric_atoms_and_records() {
    use iroha_primitives::numeric_abi::IntValueV1;
    use ivm::state_value::StateValueAtomV1;
    let ty = ivm::EmbeddedStateType::Int;
    let mut frame = IntValueV1::try_new("-7".parse().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let last = frame.last_mut().unwrap();
    *last ^= 0x01;
    let malformed = make_state_record(
        &ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Int,
            &frame,
        ))],
    );
    assert!(decode_contract_state_scalar_json(&malformed, &ty).is_err());
    let wrong_type = make_state_record(
        &ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Blob,
            b"-7",
        ))],
    );
    assert!(decode_contract_state_scalar_json(&wrong_type, &ty).is_err());
    let valid_frame = IntValueV1::try_new("-7".parse().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let mut noncanonical_record = make_state_record(
        &ty,
        vec![StateValueAtomV1::Pointer(make_tlv(
            PointerType::Int,
            &valid_frame,
        ))],
    );
    noncanonical_record.push(0);
    assert!(decode_contract_state_scalar_json(&noncanonical_record, &ty).is_err());
}
#[test]
fn contract_state_map_key_suffix_uses_canonical_numeric_pointer_envelopes() {
    let int = "42".parse::<iroha_primitives::bigint::BigInt>().unwrap();
    let decimal = "7.00"
        .parse::<iroha_primitives::numeric::Numeric>()
        .unwrap()
        .canonicalize_decimal()
        .unwrap();
    let quantity = iroha_primitives::numeric::Quantity::try_from_numeric(decimal.clone()).unwrap();
    for (ty, raw, expected) in [
        (
            ivm::EmbeddedStateType::Int,
            "42",
            ivm::numeric_tlv::encode_int(&int).unwrap(),
        ),
        (
            ivm::EmbeddedStateType::Decimal,
            "7.00",
            ivm::numeric_tlv::encode_decimal(&decimal).unwrap(),
        ),
        (
            ivm::EmbeddedStateType::Quantity,
            "7.00",
            ivm::numeric_tlv::encode_quantity(&quantity).unwrap(),
        ),
    ] {
        let expected = hex::encode(expected);
        assert_eq!(
            contract_state_stored_map_key_suffix(&ty, raw).as_deref(),
            Some(expected.as_str())
        );
    }
}
#[test]
fn decode_contract_state_scalar_json_supports_decimal_and_quantity() {
    use ivm::state_value::StateValueAtomV1;
    let decimal = "123.450"
        .parse::<iroha_primitives::numeric::Numeric>()
        .unwrap()
        .canonicalize_decimal()
        .unwrap();
    let quantity = iroha_primitives::numeric::Quantity::try_from_numeric(decimal.clone()).unwrap();
    let decimal_ty = ivm::EmbeddedStateType::Decimal;
    let quantity_ty = ivm::EmbeddedStateType::Quantity;
    let decimal_record = make_state_record(
        &decimal_ty,
        vec![StateValueAtomV1::Pointer(
            ivm::numeric_tlv::encode_decimal(&decimal).unwrap(),
        )],
    );
    let quantity_record = make_state_record(
        &quantity_ty,
        vec![StateValueAtomV1::Pointer(
            ivm::numeric_tlv::encode_quantity(&quantity).unwrap(),
        )],
    );
    let decimal_json = decode_contract_state_scalar_json(&decimal_record, &decimal_ty).unwrap();
    let quantity_json = decode_contract_state_scalar_json(&quantity_record, &quantity_ty).unwrap();
    assert_eq!(decimal_json.get(), &format!("\"{decimal}\""));
    assert_eq!(quantity_json.get(), &format!("\"{quantity}\""));
}
#[test]
fn decode_contract_state_map_value_json_preserves_struct_field_encodings() {
    use ivm::state_value::StateValueAtomV1;
    let schema = ivm::EmbeddedStateType::Struct {
        name: "MintRequestRecord".to_owned(),
        fields: vec![
            ivm::EmbeddedStateFieldDescriptor {
                name: "status".to_owned(),
                ty: ivm::EmbeddedStateType::Int,
            },
            ivm::EmbeddedStateFieldDescriptor {
                name: "approval_alias_fqn".to_owned(),
                ty: ivm::EmbeddedStateType::Bytes,
            },
        ],
    };
    let status_frame = iroha_primitives::numeric_abi::IntValueV1::try_new("1".parse().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let mut storage = BTreeMap::<String, Vec<u8>>::new();
    storage.insert(
        "Requests/mr123".to_owned(),
        make_state_record(
            &schema,
            vec![
                StateValueAtomV1::Pointer(make_tlv(PointerType::Int, &status_frame)),
                StateValueAtomV1::Pointer(make_tlv(PointerType::Blob, b"banking@centralbank")),
            ],
        ),
    );
    let decoded = decode_contract_state_map_value_json("Requests", &schema, "mr123", &|path| {
        storage.get(path).cloned()
    })
    .unwrap();
    assert_eq!(
        decoded.get(),
        "{\"approval_alias_fqn\":\"YmFua2luZ0BjZW50cmFsYmFuaw==\",\"status\":\"1\"}"
    );
}
#[test]
fn decode_contract_state_path_json_resolves_name_map_keys_containing_slashes() {
    let mut registry = BTreeMap::<String, Option<ivm::EmbeddedStateType>>::new();
    registry.insert(
        "BeneficiaryTrancheIndexByLookupKey".to_owned(),
        Some(ivm::EmbeddedStateType::StateMap {
            key: Box::new(ivm::EmbeddedStateType::Name),
            value: Box::new(ivm::EmbeddedStateType::Int),
        }),
    );
    let logical_key = "cf793f7d78c9c80f01ea2633d15951e0c51136aa24e385e78e85f8910d8a2ed9/0";
    let stored_key =
        contract_state_stored_map_key_suffix(&ivm::EmbeddedStateType::Name, logical_key).unwrap();
    let value_ty = ivm::EmbeddedStateType::Int;
    let value_frame = iroha_primitives::numeric_abi::IntValueV1::try_new("5".parse().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let storage = BTreeMap::from([(
        format!("BeneficiaryTrancheIndexByLookupKey/{stored_key}"),
        make_state_record(
            &value_ty,
            vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                PointerType::Int,
                &value_frame,
            ))],
        ),
    )]);
    let decoded = decode_contract_state_path_json(
        &registry,
        &format!("BeneficiaryTrancheIndexByLookupKey/{logical_key}"),
        &|path| storage.get(path).cloned(),
    )
    .unwrap();
    assert_eq!(decoded.get(), "\"5\"");
}
#[test]
fn decode_contract_state_logical_path_exists_handles_name_keys_with_slashes() {
    let mut registry = BTreeMap::<String, Option<ivm::EmbeddedStateType>>::new();
    registry.insert(
        "BeneficiaryTrancheIndexByLookupKey".to_owned(),
        Some(ivm::EmbeddedStateType::StateMap {
            key: Box::new(ivm::EmbeddedStateType::Name),
            value: Box::new(ivm::EmbeddedStateType::Int),
        }),
    );
    let logical_key = "beneficiary-lookup/1";
    let stored_key =
        contract_state_stored_map_key_suffix(&ivm::EmbeddedStateType::Name, logical_key).unwrap();
    let stored_path = format!("BeneficiaryTrancheIndexByLookupKey/{stored_key}");
    assert!(contract_state_logical_path_exists(
        &registry,
        &format!("BeneficiaryTrancheIndexByLookupKey/{logical_key}"),
        &|path| path == stored_path
    ));
}
#[test]
fn decode_contract_state_scalar_json_decodes_schema_bound_json() {
    let json_value = iroha_primitives::json::Json::from_str_norito(
        "{\"marketId\":\"mkt-1\",\"status\":\"open\"}",
    )
    .unwrap();
    let json_payload = norito::to_bytes(&json_value).unwrap();
    let ty = ivm::EmbeddedStateType::Json;
    let decoded = decode_contract_state_scalar_json(
        &make_state_record(
            &ty,
            vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                PointerType::Json,
                &json_payload,
            ))],
        ),
        &ty,
    )
    .unwrap();
    assert_eq!(
        decoded.get(),
        "{\"marketId\":\"mkt-1\",\"status\":\"open\"}"
    );
}
#[test]
fn decode_contract_state_scalar_json_rejects_unbound_legacy_json_payloads() {
    let json_value = iroha_primitives::json::Json::from_str_norito(
        "{\"tranche_id\":\"benefit-1\",\"beneficiary_account_id\":\"i105-user\"}",
    )
    .unwrap();
    let json_payload = norito::to_bytes(&json_value).unwrap();
    let error = decode_contract_state_scalar_json(&json_payload, &ivm::EmbeddedStateType::Json)
        .unwrap_err();
    assert!(error.contains("record"));
}
#[test]
fn decode_contract_state_scalar_json_rejects_policyless_norito_json_wrapper() {
    let json_value = iroha_primitives::json::Json::from_str_norito(
        "{\"tranche_id\":\"benefit-1\",\"beneficiary_account_id\":\"i105-user\"}",
    )
    .unwrap();
    let json_payload = norito::to_bytes(&json_value).unwrap();
    let error = decode_contract_state_scalar_json(
        &make_state_record(
            &ivm::EmbeddedStateType::Json,
            vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
                PointerType::NoritoBytes,
                &json_payload,
            ))],
        ),
        &ivm::EmbeddedStateType::Json,
    )
    .unwrap_err();
    assert!(error.contains("expected Json payload"));
}
#[test]
fn decode_contract_state_scalar_json_rejects_schema_confusion() {
    let int_ty = ivm::EmbeddedStateType::Int;
    let frame = iroha_primitives::numeric_abi::IntValueV1::try_new("7".parse().unwrap())
        .unwrap()
        .encode_frame()
        .unwrap();
    let encoded = make_state_record(
        &int_ty,
        vec![ivm::state_value::StateValueAtomV1::Pointer(make_tlv(
            PointerType::Int,
            &frame,
        ))],
    );
    let error =
        decode_contract_state_scalar_json(&encoded, &ivm::EmbeddedStateType::Quantity).unwrap_err();
    assert!(error.contains("schema"));
}
#[test]
fn contract_state_quantity_map_keys_use_canonical_tlv_bytes() {
    let ty = ivm::EmbeddedStateType::Quantity;
    let canonical = contract_state_stored_map_key_suffix(&ty, "7").unwrap();
    let equivalent = contract_state_stored_map_key_suffix(&ty, "7.00").unwrap();
    assert_eq!(canonical, equivalent);
    let encoded = hex::decode(&canonical).unwrap();
    let tlv = ivm::pointer_abi::validate_tlv_bytes(&encoded).unwrap();
    assert_eq!(tlv.type_id, PointerType::Quantity);
    assert_eq!(
        contract_state_logical_map_key_suffix(&ty, &canonical).as_deref(),
        Some("7"),
    );
    assert_eq!(
        match_contract_state_map_key_suffix("Prices", &ty, "Other/path").unwrap(),
        None
    );
    assert_eq!(
        match_contract_state_map_key_suffix("Prices", &ty, &format!("Prices/{canonical}")).unwrap(),
        Some((format!("tlv-{canonical}"), canonical.clone()))
    );
    let uppercase = canonical.to_ascii_uppercase();
    assert_ne!(uppercase, canonical);
    for invalid_path in [
        format!("Prices/{uppercase}"),
        "Prices/abc".to_owned(),
        "Prices/zz".to_owned(),
    ] {
        assert!(match_contract_state_map_key_suffix("Prices", &ty, &invalid_path).is_err(),);
    }
    assert!(
        match_contract_state_map_key_suffix(
            "Prices",
            &ivm::EmbeddedStateType::String,
            &format!("Prices/{canonical}"),
        )
        .is_err(),
    );
    let mut corrupt = canonical.clone().into_bytes();
    let last = corrupt.last_mut().unwrap();
    *last = if *last == b'0' { b'1' } else { b'0' };
    let corrupt = String::from_utf8(corrupt).unwrap();
    assert!(
        match_contract_state_map_key_suffix("Prices", &ty, &format!("Prices/{corrupt}")).is_err(),
    );
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let false_key = hex::encode(norito::to_bytes(&0_i64).unwrap());
    let true_key = hex::encode(norito::to_bytes(&1_i64).unwrap());
    let invalid_bool = hex::encode(norito::to_bytes(&2_i64).unwrap());
    for key in [false_key, true_key] {
        assert_eq!(
            match_contract_state_map_key_suffix(
                "Flags",
                &ivm::EmbeddedStateType::Bool,
                &format!("Flags/{key}"),
            )
            .unwrap(),
            Some((format!("tlv-{key}"), key)),
        );
    }
    assert!(
        match_contract_state_map_key_suffix(
            "Flags",
            &ivm::EmbeddedStateType::Bool,
            &format!("Flags/{invalid_bool}"),
        )
        .is_err(),
    );
}
#[test]
fn contract_state_invalid_typed_map_keys_never_fall_back_to_raw_paths() {
    let registry = BTreeMap::from([(
        "Prices".to_owned(),
        Some(ivm::EmbeddedStateType::StateMap {
            key: Box::new(ivm::EmbeddedStateType::Quantity),
            value: Box::new(ivm::EmbeddedStateType::Int),
        }),
    )]);
    let raw_legacy_path = "Prices/not-a-quantity";
    let storage = BTreeMap::from([(raw_legacy_path.to_owned(), vec![0x7f])]);
    assert_eq!(
        contract_state_logical_map_entry_value(&registry, raw_legacy_path, &|path| {
            storage.get(path).cloned()
        }),
        None
    );
    assert!(!contract_state_logical_path_exists(
        &registry,
        raw_legacy_path,
        &|path| storage.contains_key(path),
    ));
    let error = decode_contract_state_path_json(&registry, raw_legacy_path, &|path| {
        storage.get(path).cloned()
    })
    .unwrap_err();
    assert!(error.contains("not valid for the deployed key schema"));
    let canonical =
        contract_state_stored_map_key_suffix(&ivm::EmbeddedStateType::Quantity, "7").unwrap();
    let canonical_storage = BTreeMap::from([(format!("Prices/{canonical}"), vec![0x7f])]);
    assert_eq!(
        contract_state_logical_map_entry_value(
            &registry,
            &format!("Prices/{canonical}"),
            &|path| canonical_storage.get(path).cloned(),
        ),
        None
    );
    assert_eq!(
        contract_state_logical_map_entry_value(
            &registry,
            &format!("Prices/tlv-{canonical}"),
            &|path| canonical_storage.get(path).cloned(),
        ),
        Some(vec![0x7f])
    );
}
#[test]
fn contract_state_logical_keys_can_escape_the_physical_tlv_namespace() {
    for ty in [
        ivm::EmbeddedStateType::String,
        ivm::EmbeddedStateType::Bytes,
        ivm::EmbeddedStateType::Name,
    ] {
        let expected = encode_contract_state_pointer_tlv_bytes(&ty, "tlv-deadbeef").unwrap();
        assert_eq!(
            contract_state_stored_map_key_suffix(&ty, "logical-tlv-deadbeef"),
            Some(hex::encode(expected))
        );
        assert_eq!(
            contract_state_stored_map_key_suffix(&ty, "tlv-deadbeef"),
            None
        );
    }
}
#[test]
fn contract_state_numeric_map_keys_use_exact_nominal_pointer_envelopes() {
    for (ty, first, equivalent) in [
        (ivm::EmbeddedStateType::Int, "7", "7"),
        (ivm::EmbeddedStateType::Decimal, "7.00", "7"),
        (ivm::EmbeddedStateType::Quantity, "7.00", "7"),
    ] {
        let suffix = contract_state_stored_map_key_suffix(&ty, first).unwrap();
        let canonical = encode_contract_state_pointer_tlv_bytes(&ty, equivalent).unwrap();
        assert_eq!(suffix, hex::encode(canonical));
        assert_eq!(
            suffix,
            contract_state_stored_map_key_suffix(&ty, equivalent).unwrap()
        );
    }
    assert!(
        contract_state_stored_map_key_suffix(&ivm::EmbeddedStateType::Quantity, "-1").is_none()
    );
}
