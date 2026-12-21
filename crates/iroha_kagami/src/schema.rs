use super::*;
use crate::tui;
use iroha_genesis::RawGenesisTransaction;
use iroha_schema::{IntoSchema, MetaMap, Metadata};
use std::{fs::File, path::PathBuf};
#[derive(ClapArgs, Debug, Clone)]
pub struct Args {
    /// Optional path to output genesis schema
    #[clap(long = "genesis-out")]
    genesis_out: Option<PathBuf>,
}
impl<T: Write> RunArgs<T> for Args {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        tui::status("Generating Iroha schema descriptors");
        let schemas = iroha_schema_gen::build_schemas();
        validate_schema(&schemas);
        writeln!(writer, "{}", norito::json::to_json_pretty(&schemas)?)
            .wrap_err("Failed to write schema.")?;
        if let Some(path) = self.genesis_out {
            let mut genesis_map = MetaMap::new();
            RawGenesisTransaction::update_schema_map(&mut genesis_map);
            let mut file = BufWriter::new(File::create(path)?);
            writeln!(file, "{}", norito::json::to_json_pretty(&genesis_map)?)
                .wrap_err("Failed to write genesis schema.")?;
        }
        tui::success("Schema generation complete");
        Ok(())
    }
}
fn validate_schema(map: &MetaMap) {
    for (owner_id, entry) in map.iter() {
        let check = |referenced, context: std::fmt::Arguments<'_>| {
            assert!(
                map.get_entry(referenced).is_some(),
                "Schema entry {} ({owner_id:?}) references missing {context} type {referenced:?}",
                entry.type_name,
            );
        };
        match &entry.metadata {
            Metadata::Struct(fields) => {
                for field in &fields.declarations {
                    check(field.ty, format_args!("field `{}`", field.name));
                }
            }
            Metadata::Tuple(tuple) => {
                for (index, &ty) in tuple.types.iter().enumerate() {
                    check(ty, format_args!("tuple field {index}"));
                }
            }
            Metadata::Enum(variants) => {
                for variant in &variants.variants {
                    if let Some(ty) = variant.ty {
                        check(ty, format_args!("enum variant `{}`", variant.tag));
                    }
                }
            }
            Metadata::FixedPoint(fixed) => check(fixed.base, format_args!("fixed-point base")),
            Metadata::Array(array) => check(array.ty, format_args!("array element")),
            Metadata::Vec(vector) => check(vector.ty, format_args!("Vec element")),
            Metadata::Map(map) => {
                check(map.key, format_args!("map key"));
                check(map.value, format_args!("map value"));
            }
            Metadata::Option(ty) => check(*ty, format_args!("Option value")),
            Metadata::Result(result) => {
                check(result.ok, format_args!("Result ok"));
                check(result.err, format_args!("Result err"));
            }
            Metadata::Bitmap(bitmap) => check(bitmap.repr, format_args!("bitmap repr")),
            Metadata::Int(_) | Metadata::Float(_) | Metadata::String | Metadata::Bool => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_resolves_nested_types_and_transparent_wrappers() {
        validate_schema(&Result::<Vec<Box<u8>>, Option<String>>::schema());
    }

    #[test]
    #[should_panic(expected = "references missing enum variant `Item` type")]
    fn missing_reference_names_the_variant() {
        let mut map = MetaMap::new();
        map.insert::<u16>(Metadata::enum_variants(&[
            ("Empty", 0, None),
            ("Item", 1, Some(core::any::TypeId::of::<u8>())),
        ]));
        validate_schema(&map);
    }
}
