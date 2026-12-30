use super::*;
use crate::tui;
use iroha_genesis::RawGenesisTransaction;
use iroha_schema::{IntoSchema, MetaMap};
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
        entry.metadata.for_each_reference(|referenced, context| {
            assert!(
                map.get_entry(referenced).is_some(),
                "Schema entry {} ({owner_id:?}) references missing {context} type {referenced:?}",
                entry.type_name,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use iroha_schema::Metadata;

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
