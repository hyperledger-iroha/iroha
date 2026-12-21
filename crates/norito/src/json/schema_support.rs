//! JSON rendering of schema metadata and schema definitions for JSON values.

use core::any::TypeId;
use std::collections::{BTreeMap, btree_map::Entry};

use iroha_schema::{
    FloatMode, Ident, IntMode, IntoSchema, MetaMap, Metadata, TypeId as SchemaTypeId,
};

use super::{JsonSerialize, Map, Number, Value};

impl JsonSerialize for MetaMap {
    fn json_serialize(&self, out: &mut String) {
        let mut sorted = Map::new();
        let mut duplicates = BTreeMap::new();
        for (_, entry) in self.iter() {
            // Transparent wrappers can refer to different Rust types while
            // exposing the same name. Compare only after resolving references.
            let value = metadata_to_value(self, &entry.metadata);
            match sorted.entry(entry.type_name.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(value);
                }
                Entry::Occupied(slot) if slot.get() != &value => {
                    duplicates
                        .entry(entry.type_name.as_str())
                        .or_insert_with(|| vec![slot.get().clone()])
                        .push(value);
                }
                Entry::Occupied(_) => {}
            }
        }
        assert!(
            duplicates.is_empty(),
            "Duplicate type names: {duplicates:#?}"
        );
        Value::Object(sorted).json_serialize(out);
    }
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let mut map = Map::new();
    for (name, value) in fields {
        map.insert(name.to_owned(), value);
    }
    Value::Object(map)
}

fn array<T>(items: &[T], render: impl FnMut(&T) -> Value) -> Value {
    Value::Array(items.iter().map(render).collect())
}

fn metadata_to_value(schema: &MetaMap, metadata: &Metadata) -> Value {
    let name = |id, context: &str| {
        let entry = schema.get_entry(id).unwrap_or_else(|| {
            panic!("Failed to find type id `{id:?}` while serializing {context}")
        });
        Value::String(entry.type_name.clone())
    };
    let (tag, value) = match metadata {
        Metadata::String => return name(TypeId::of::<String>(), "Metadata::String"),
        Metadata::Bool => return name(TypeId::of::<bool>(), "Metadata::Bool"),
        Metadata::Int(IntMode::FixedWidth) => ("Int", "FixedWidth".into()),
        Metadata::Int(IntMode::Compact) => ("Int", "Compact".into()),
        Metadata::Float(FloatMode::Binary32) => ("Float", "Binary32".into()),
        Metadata::Float(FloatMode::Binary64) => ("Float", "Binary64".into()),
        Metadata::Option(inner) => ("Option", name(*inner, "Metadata::Option")),
        Metadata::Vec(vector) => ("Vec", name(vector.ty, "Metadata::Vec")),
        Metadata::Tuple(tuple) => match tuple.types.as_slice() {
            [] => return Value::Null,
            [ty] => return name(*ty, "Tuple::Single"),
            types => ("Tuple", array(types, |ty| name(*ty, "Tuple::Multi"))),
        },
        Metadata::Struct(fields) => (
            "Struct",
            array(&fields.declarations, |field| {
                object([
                    ("name", field.name.as_str().into()),
                    ("type", name(field.ty, "StructDecl")),
                ])
            }),
        ),
        Metadata::Enum(variants) => (
            "Enum",
            array(&variants.variants, |variant| {
                let mut fields = Map::new();
                fields.insert("tag".into(), variant.tag.as_str().into());
                fields.insert("discriminant".into(), variant.discriminant.into());
                if let Some(ty) = variant.ty {
                    fields.insert("type".into(), name(ty, "EnumDecl"));
                }
                Value::Object(fields)
            }),
        ),
        Metadata::FixedPoint(fixed) => (
            "FixedPoint",
            object([
                ("base", name(fixed.base, "FixedPoint::base")),
                ("decimal_places", fixed.decimal_places.into()),
            ]),
        ),
        Metadata::Array(meta) => (
            "Array",
            object([
                ("type", name(meta.ty, "ArrayMeta::type")),
                ("len", meta.len.into()),
            ]),
        ),
        Metadata::Map(map) => (
            "Map",
            object([
                ("key", name(map.key, "MapMeta::key")),
                ("value", name(map.value, "MapMeta::value")),
            ]),
        ),
        Metadata::Result(result) => (
            "Result",
            object([
                ("ok", name(result.ok, "ResultMeta::ok")),
                ("err", name(result.err, "ResultMeta::err")),
            ]),
        ),
        Metadata::Bitmap(bitmap) => (
            "Bitmap",
            object([
                ("repr", name(bitmap.repr, "BitmapMeta::repr")),
                (
                    "masks",
                    array(&bitmap.masks, |mask| {
                        object([
                            ("name", mask.name.as_str().into()),
                            ("mask", mask.mask.into()),
                        ])
                    }),
                ),
            ]),
        ),
    };
    object([(tag, value)])
}

impl SchemaTypeId for Number {
    fn id() -> Ident {
        core::any::type_name::<Self>().to_owned()
    }
}

impl IntoSchema for Number {
    fn type_name() -> Ident {
        Self::id()
    }

    fn update_schema_map(map: &mut MetaMap) {
        if map.contains_key::<Self>() {
            return;
        }
        map.insert::<Self>(Metadata::enum_variants(&[
            ("I64", 0, Some(TypeId::of::<i64>())),
            ("U64", 1, Some(TypeId::of::<u64>())),
            ("U128", 2, Some(TypeId::of::<u128>())),
            ("F64", 3, Some(TypeId::of::<f64>())),
        ]));
        i64::update_schema_map(map);
        u64::update_schema_map(map);
        u128::update_schema_map(map);
        f64::update_schema_map(map);
    }
}

impl SchemaTypeId for Value {
    fn id() -> Ident {
        core::any::type_name::<Self>().to_owned()
    }
}

impl IntoSchema for Value {
    fn type_name() -> Ident {
        Self::id()
    }

    fn update_schema_map(map: &mut MetaMap) {
        if map.contains_key::<Self>() {
            return;
        }
        // Register the parent before the array and object refer back to it.
        map.insert::<Self>(Metadata::enum_variants(&[
            ("Null", 0, None),
            ("Bool", 1, Some(TypeId::of::<bool>())),
            ("Number", 2, Some(TypeId::of::<Number>())),
            ("String", 3, Some(TypeId::of::<String>())),
            ("Array", 4, Some(TypeId::of::<Vec<Self>>())),
            ("Object", 5, Some(TypeId::of::<Map>())),
        ]));
        bool::update_schema_map(map);
        Number::update_schema_map(map);
        String::update_schema_map(map);
        Vec::<Self>::update_schema_map(map);
        Map::update_schema_map(map);
    }
}

#[cfg(test)]
mod tests {
    use iroha_schema::{ArrayMeta, BitmapMask, BitmapMeta, FixedMeta, MapMeta};

    use super::*;
    use crate::json::{to_json, to_value};

    #[test]
    fn rendering_appends_sorted_fields_and_preserves_full_width_numbers() {
        let mut schema = u8::schema();
        let ty = TypeId::of::<u8>();
        schema.insert::<u16>(Metadata::FixedPoint(FixedMeta {
            base: ty,
            decimal_places: 3,
        }));
        schema.insert::<u32>(Metadata::Array(ArrayMeta { ty, len: u128::MAX }));
        schema.insert::<u64>(Metadata::Map(MapMeta {
            key: ty,
            value: TypeId::of::<u16>(),
        }));
        schema.insert::<u128>(Metadata::Bitmap(BitmapMeta {
            repr: ty,
            masks: vec![
                BitmapMask {
                    name: "write".into(),
                    mask: 2,
                },
                BitmapMask {
                    name: "read".into(),
                    mask: 1,
                },
            ],
        }));
        let mut out = String::from("prefix");
        schema.json_serialize(&mut out);
        assert_eq!(
            out,
            concat!(
                r#"prefix{"u128":{"Bitmap":{"masks":[{"mask":2,"name":"write"},{"mask":1,"name":"read"}],"repr":"u8"}},"#,
                r#""u16":{"FixedPoint":{"base":"u8","decimal_places":3}},"#,
                r#""u32":{"Array":{"len":340282366920938463463374607431768211455,"type":"u8"}},"#,
                r#""u64":{"Map":{"key":"u8","value":"u16"}},"u8":{"Int":"FixedWidth"}}"#
            )
        );
    }

    #[test]
    fn transparent_references_collapse_after_resolving_names() {
        let mut schema = Vec::<u8>::schema();
        Vec::<Box<u8>>::update_schema_map(&mut schema);
        assert_ne!(schema.get::<Vec<u8>>(), schema.get::<Vec<Box<u8>>>());
        assert_eq!(
            to_json(&schema).unwrap(),
            r#"{"Vec<u8>":{"Vec":"u8"},"u8":{"Int":"FixedWidth"}}"#
        );
    }

    #[test]
    #[should_panic(expected = "Duplicate type names")]
    fn conflicting_definitions_of_one_name_are_rejected() {
        let mut schema = Box::<u8>::schema();
        schema.insert::<Box<u8>>(Metadata::Int(IntMode::Compact));
        schema.json_serialize(&mut String::new());
    }

    #[test]
    #[should_panic(expected = "while serializing Metadata::Vec")]
    fn missing_reference_reports_its_context() {
        let mut schema = Vec::<u8>::schema();
        schema.remove::<u8>();
        schema.json_serialize(&mut String::new());
    }

    #[test]
    fn recursive_json_schema_registers_each_type_once() {
        let mut schema = Value::schema();
        let original = schema.clone();
        Value::update_schema_map(&mut schema);
        assert_eq!(schema, original);
        assert_eq!(schema.iter().count(), 10);

        let rendered = to_value(&schema).unwrap();
        let variants = &rendered[Value::type_name().as_str()]["Enum"];
        assert_eq!(
            to_json(&variants[0]).unwrap(),
            r#"{"discriminant":0,"tag":"Null"}"#
        );
        assert_eq!(
            variants[4]["type"],
            Value::String(Vec::<Value>::type_name())
        );
        assert_eq!(variants[5]["type"], Value::String(Map::type_name()));
        let numbers = &rendered[Number::type_name().as_str()]["Enum"];
        for (index, tag) in ["I64", "U64", "U128", "F64"].into_iter().enumerate() {
            assert_eq!(numbers[index]["tag"].as_str(), Some(tag));
            assert_eq!(numbers[index]["discriminant"].as_u64(), Some(index as u64));
            assert_eq!(
                numbers[index]["type"],
                Value::String(tag.to_ascii_lowercase())
            );
        }
    }
}
