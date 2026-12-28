//! Targeted AoS enum roundtrip tests for Norito derives.
#![allow(clippy::size_of_ref)]
use iroha_schema::IntoSchema;
use norito::{NoritoDeserialize, from_bytes, to_bytes};

#[derive(
    IntoSchema, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq,
)]
struct TuplePayload {
    value: u64,
    text: String,
}

#[derive(
    IntoSchema, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq,
)]
struct StructPayload {
    name: String,
    data: Vec<u8>,
    tag: [u8; 4],
}

#[derive(
    IntoSchema, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq,
)]
enum AoSEnum {
    Unit,
    Tuple(TuplePayload),
    Struct(StructPayload),
}

#[derive(norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq)]
#[norito(decode_from_slice)]
#[cfg_attr(
    feature = "schema-structural",
    derive(iroha_schema::IntoSchema),
    schema(transparent = "schema::AoSNamedEnum")
)]
enum AoSNamedEnum {
    StructLike {
        label: String,
        data: Vec<u8>,
        code: u16,
    },
    Unit,
}

#[derive(
    IntoSchema, norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq,
)]
enum AoSU8ArrayEnum {
    Unit,
    Bytes([u8; 12]),
}

#[derive(norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq)]
#[cfg_attr(
    feature = "schema-structural",
    derive(iroha_schema::IntoSchema),
    schema(transparent = "schema::NamedArrayEnum")
)]
enum NamedArrayEnum {
    Raw { prefix: i32, bytes: [u8; 32] },
}

#[derive(norito::derive::NoritoSerialize, norito::derive::NoritoDeserialize, Debug, PartialEq)]
#[cfg_attr(feature = "schema-structural", derive(iroha_schema::IntoSchema))]
struct NestedNamedArray {
    first: String,
    value: NamedArrayEnum,
    last: String,
}

// The schema model represents each named variant with a single payload type.
// Keep the codec fixtures named so they still exercise the named-field derives.
#[cfg(feature = "schema-structural")]
mod schema {
    use iroha_schema::IntoSchema;

    #[derive(IntoSchema)]
    #[allow(dead_code)]
    pub(super) enum AoSNamedEnum {
        StructLike(StructLikeFields),
        Unit,
    }

    #[derive(IntoSchema)]
    #[allow(dead_code)]
    pub(super) struct StructLikeFields {
        label: String,
        data: Vec<u8>,
        code: u16,
    }

    #[derive(IntoSchema)]
    #[allow(dead_code)]
    pub(super) enum NamedArrayEnum {
        Raw(RawFields),
    }

    #[derive(IntoSchema)]
    #[allow(dead_code)]
    pub(super) struct RawFields {
        prefix: i32,
        bytes: [u8; 32],
    }
}

#[cfg(feature = "schema-structural")]
#[test]
fn named_variant_schemas_include_their_fields() {
    let named = AoSNamedEnum::schema();
    assert!(named.contains_key::<schema::StructLikeFields>());
    assert!(named.contains_key::<u16>());
    let nested = NestedNamedArray::schema();
    assert!(nested.contains_key::<schema::RawFields>());
    assert!(nested.contains_key::<[u8; 32]>());
}

#[test]
fn enum_decode_checks_the_same_schema_as_encode() {
    let expected = <AoSEnum as norito::NoritoSerialize>::schema_hash();
    assert_eq!(<AoSEnum as NoritoDeserialize>::schema_hash(), expected);
    #[cfg(feature = "schema-structural")]
    assert_eq!(expected, norito::core::schema_hash_structural::<AoSEnum>());
    #[cfg(not(feature = "schema-structural"))]
    assert_eq!(expected, norito::core::type_name_schema_hash::<AoSEnum>());

    // Both enums have a unit variant at tag zero, but their schemas differ.
    let bytes = to_bytes(&AoSEnum::Unit).unwrap();
    assert!(matches!(
        from_bytes::<AoSU8ArrayEnum>(&bytes),
        Err(norito::core::Error::SchemaMismatch)
    ));
}

#[test]
fn aos_enum_roundtrip_unit() {
    let v = AoSEnum::Unit;
    let bytes = to_bytes(&v).unwrap();
    let arch = from_bytes::<AoSEnum>(&bytes).unwrap();
    let back = <AoSEnum as NoritoDeserialize>::deserialize(arch);
    assert_eq!(v, back);
}

#[test]
fn aos_enum_roundtrip_tuple() {
    let v = AoSEnum::Tuple(TuplePayload {
        value: 42,
        text: "hello".to_string(),
    });
    let bytes = to_bytes(&v).unwrap();
    let arch = from_bytes::<AoSEnum>(&bytes).unwrap();
    let back = <AoSEnum as NoritoDeserialize>::deserialize(arch);
    assert_eq!(v, back);
}

#[test]
fn aos_enum_roundtrip_struct() {
    let v = AoSEnum::Struct(StructPayload {
        name: "abc".to_string(),
        data: vec![1, 2, 3, 4, 5],
        tag: *b"TAG!",
    });
    let bytes = to_bytes(&v).unwrap();
    let arch = from_bytes::<AoSEnum>(&bytes).unwrap();
    let back = <AoSEnum as NoritoDeserialize>::deserialize(arch);
    assert_eq!(v, back);
}

#[test]
fn aos_enum_roundtrip_named_variant() {
    let v = AoSNamedEnum::StructLike {
        label: "named".to_string(),
        data: vec![1, 2, 3, 4],
        code: 7,
    };
    let bytes = to_bytes(&v).unwrap();
    let view = norito::core::from_bytes_view(&bytes).unwrap();
    let back: AoSNamedEnum = view.decode().expect("decode named enum");
    assert_eq!(v, back);
}

#[test]
fn aos_enum_roundtrip_u8_array_unpacked() {
    let _guard = norito::core::DecodeFlagsGuard::enter(0);
    let v = AoSU8ArrayEnum::Bytes([0xAB; 12]);
    let bytes = to_bytes(&v).unwrap();
    let arch = from_bytes::<AoSU8ArrayEnum>(&bytes).unwrap();
    let back = <AoSU8ArrayEnum as NoritoDeserialize>::deserialize(arch);
    assert_eq!(v, back);
}

#[test]
fn aos_nested_named_variant_with_u8_array_roundtrips() {
    let v = NestedNamedArray {
        first: "before".to_owned(),
        value: NamedArrayEnum::Raw {
            prefix: -1,
            bytes: [0xAB; 32],
        },
        last: "after".to_owned(),
    };
    let bytes = to_bytes(&v).unwrap();
    let back: NestedNamedArray = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(v, back);
}
