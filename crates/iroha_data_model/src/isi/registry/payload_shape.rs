//! Instruction payload shapes shared by the frozen layout tests and the Makoto corpus.

use core::any::TypeId;

use iroha_schema::{FloatMode, IntMode, Metadata};

/// The baseline separates list items with commas and requires a closed schema.
/// The corpus uses pipes and labels missing references for inspection.
pub(super) fn render<'a>(
    metadata: &Metadata,
    separator: &str,
    id: impl Fn(TypeId) -> &'a str,
) -> String {
    let list = |items: Vec<String>| items.join(separator);
    match metadata {
        Metadata::Struct(fields) => format!(
            "struct{{{}}}",
            list(
                fields
                    .declarations
                    .iter()
                    .map(|field| format!("{}:{}", field.name, id(field.ty)))
                    .collect()
            )
        ),
        Metadata::Tuple(fields) => {
            format!(
                "tuple({})",
                fields
                    .types
                    .iter()
                    .copied()
                    .map(id)
                    .collect::<Vec<_>>()
                    .join(separator)
            )
        }
        Metadata::Enum(variants) => format!(
            "enum{{{}}}",
            list(
                variants
                    .variants
                    .iter()
                    .map(|variant| match variant.ty {
                        Some(ty) => format!("{}#{}({})", variant.tag, variant.discriminant, id(ty)),
                        None => format!("{}#{}", variant.tag, variant.discriminant),
                    })
                    .collect()
            )
        ),
        Metadata::Int(IntMode::FixedWidth) => "int".to_owned(),
        Metadata::Int(IntMode::Compact) => "compact-int".to_owned(),
        Metadata::Float(FloatMode::Binary32) => "binary32".to_owned(),
        Metadata::Float(FloatMode::Binary64) => "binary64".to_owned(),
        Metadata::String => "string".to_owned(),
        Metadata::Bool => "bool".to_owned(),
        Metadata::FixedPoint(fixed) => {
            format!("fixed({};{})", id(fixed.base), fixed.decimal_places)
        }
        Metadata::Array(array) => format!("array[{};{}]", id(array.ty), array.len),
        Metadata::Vec(vector) => format!("vec<{}>", id(vector.ty)),
        Metadata::Map(map) => format!("map<{},{}>", id(map.key), id(map.value)),
        Metadata::Option(ty) => format!("option<{}>", id(*ty)),
        Metadata::Result(result) => format!("result<{},{}>", id(result.ok), id(result.err)),
        Metadata::Bitmap(bitmap) => format!(
            "bitmap<{}>{{{}}}",
            id(bitmap.repr),
            list(
                bitmap
                    .masks
                    .iter()
                    .map(|mask| format!("{}={}", mask.name, mask.mask))
                    .collect()
            )
        ),
    }
}
