//! This test checks how the json-serialized schema looks like.
#![allow(unexpected_cfgs)]
#![allow(dead_code)]

use iroha_schema::{IntoSchema, MetaMap};
use norito::json::Value;

const SCHEMA_GOLDEN_V1: &str = include_str!("fixtures/schema_semantics.v1.json");

fn fixture_case(name: &str) -> Value {
    let fixture = norito::json::from_str::<Value>(SCHEMA_GOLDEN_V1)
        .expect("schema semantic golden must be valid Norito JSON");
    let root = fixture
        .as_object()
        .expect("schema golden root must be an object");
    assert_eq!(root.len(), 3, "schema golden root field count drift");
    assert_eq!(root["format"].as_str(), Some("iroha-schema-semantics-v1"));
    assert_eq!(root["case_count"].as_u64(), Some(28));
    let cases = root["cases"]
        .as_object()
        .expect("schema golden cases must be an object");
    assert_eq!(cases.len(), 28, "schema golden case count drift");
    match cases.get(name) {
        Some(case) => case.clone(),
        None => panic!("missing schema golden case {name}"),
    }
}

pub(super) fn assert_full_schema(name: &str, actual: MetaMap) {
    let case = fixture_case(name);
    let case = case
        .as_object()
        .expect("schema golden case must be an object");
    assert_eq!(case.len(), 3, "full-schema golden field count drift");
    assert_eq!(case["scope"].as_str(), Some("full"));
    let mut identities = Vec::new();
    for (_, entry) in actual.iter() {
        let mut identity = entry.type_id.clone();
        identity.push('\0');
        identity.push_str(&entry.type_name);
        identities.push(identity);
    }
    identities.sort();
    assert_eq!(
        norito::json::to_value(&identities).unwrap(),
        case["identities"]
    );
    assert_eq!(norito::json::to_value(&actual).unwrap(), case["schema"]);
}

pub(super) fn assert_schema_entry(name: &str, actual_name: &str, actual: MetaMap) {
    let case = fixture_case(name);
    let case = case
        .as_object()
        .expect("schema golden case must be an object");
    assert_eq!(case.len(), 3, "schema-entry golden field count drift");
    assert_eq!(case["scope"].as_str(), Some("entry"));
    assert_eq!(case["type_name"].as_str(), Some(actual_name));
    let actual = norito::json::to_value(&actual).unwrap();
    assert_eq!(actual.get(actual_name).unwrap(), &case["schema"]);
}

/// Defines a local schema type and checks it against the v1 semantic golden.
macro_rules! check_schema {
    ($(#[$($meta:tt)*])* struct $ty:ident) => {{
        #[derive(IntoSchema)]
        $(#[$($meta)*])*
        struct $ty;
        check_schema!(@impl $ty);
    }};
    ($(#[$($meta:tt)*])* struct $ty:ident ($($body:tt)*)) => {{
        #[derive(IntoSchema)]
        $(#[$($meta)*])*
        struct $ty($($body)*);
        check_schema!(@impl $ty);
    }};
    ($(#[$($meta:tt)*])* struct $ty:ident {$($body:tt)*}) => {{
        #[derive(IntoSchema)]
        $(#[$($meta)*])*
        struct $ty {$($body)*}
        check_schema!(@impl $ty);
    }};
    ($(#[$($meta:tt)*])* enum $ty:ident {$($body:tt)*}) => {{
        #[derive(IntoSchema)]
        $(#[$($meta)*])*
        enum $ty {$($body)*}
        check_schema!(@impl $ty);
    }};
    (@impl $ty:ident) => {{
        crate::schema_json::assert_schema_entry(
            stringify!($ty),
            &$ty::type_name(),
            $ty::schema(),
        );
    }};
}

#[test]
fn test_struct() {
    check_schema!(
        struct EmptyNamedStruct {}
    );

    // this behaviour is weird...
    check_schema!(struct EmptyTupleStruct());
    check_schema!(struct UnitStruct);
    check_schema!(
        struct NormalStruct {
            normal_field_1: u32,
            normal_field_2: u32,
        }
    );
    check_schema!(struct NewtypeStruct(u32));
    check_schema!(
        struct TupleStruct(u32, u32)
    );
}

#[test]
fn test_struct_codec_attr() {
    check_schema!(
        struct SkipField {
            #[codec(skip)]
            skipped_field: u32,
            normal_field: u32,
        }
    );
    check_schema!(
        struct CompactField {
            #[codec(compact)]
            compact_field: u32,
        }
    );
}

#[test]
fn test_transparent() {
    check_schema!(
        #[schema(transparent)]
        struct TransparentStruct(u32)
    );
    check_schema!(
        #[schema(transparent = "u32")]
        struct TransparentStructExplicitInt {
            a: u32,
            b: i32,
        }
    );
    check_schema!(
        #[schema(transparent = "String")]
        struct TransparentStructExplicitString {
            a: u32,
            b: i32,
        }
    );
    check_schema!(
        #[schema(transparent = "String")]
        enum TransparentEnum {
            Variant1,
            Variant2,
        }
    );
}

#[test]
fn test_enum() {
    check_schema!(
        enum EmptyEnum {}
    );
    check_schema!(
        enum DatalessEnum {
            Variant1,
            Variant2,
        }
    );
    check_schema!(
        enum DataEnum {
            Variant1(u32),
            // these variants are not supported by the schema
            //Variant2(u32, u32),
            //Variant2 { a: u32, b: u32 },
            Variant3(String),
        }
    );
}

#[test]
fn test_enum_with_norito_rename_all() {
    check_schema!(
        #[norito(rename_all = "kebab-case")]
        enum BackendTag {
            Halo2IpaPasta,
            #[norito(rename = "halo2-bn254")]
            Halo2Bn254,
            Unsupported,
        }
    );
}

#[test]
fn test_enum_codec_attr() {
    check_schema!(
        enum SkipEnum {
            #[codec(skip)]
            Variant1,
            Variant2,
        }
    );
    check_schema!(
        enum IndexEnum {
            Variant1 = 12,
            #[codec(index = 42)]
            Variant2,
        }
    );
    check_schema!(
        enum IndexDataEnum {
            #[codec(index = 42)]
            Variant2(u32),
        }
    );
}
