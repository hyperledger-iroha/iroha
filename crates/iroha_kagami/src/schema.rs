use super::*;
use crate::tui;
use iroha_genesis::RawGenesisTransaction;
use iroha_schema::{IntoSchema, MetaMap};
use std::path::{Path, PathBuf};
#[derive(ClapArgs, Debug, Clone)]
pub struct Args {
    /// Optional path to output genesis schema
    #[clap(long = "genesis-out")]
    genesis_out: Option<PathBuf>,
    /// Optional path to output the SDK permission token schema and its dependencies
    #[clap(long)]
    permissions_out: Option<PathBuf>,
}
impl<T: Write> RunArgs<T> for Args {
    fn run(self, writer: &mut BufWriter<T>) -> Outcome {
        if let (Some(genesis), Some(permissions)) = (&self.genesis_out, &self.permissions_out) {
            color_eyre::eyre::ensure!(
                crate::atomic_output::resolve_output_file(genesis)?
                    != crate::atomic_output::resolve_output_file(permissions)?,
                "genesis and permission schema outputs must be distinct"
            );
        }
        tui::status("Generating Iroha schema descriptors");
        let schemas = iroha_schema_gen::build_schemas();
        validate_schema(&schemas);
        writeln!(writer, "{}", norito::json::to_json_pretty(&schemas)?)
            .wrap_err("Failed to write schema.")?;
        if let Some(path) = self.genesis_out {
            let mut genesis_map = MetaMap::new();
            RawGenesisTransaction::update_schema_map(&mut genesis_map);
            write_schema(&path, &genesis_map)?;
        }
        if let Some(path) = self.permissions_out {
            write_schema(&path, &iroha_schema_gen::build_permission_schemas())?;
        }
        tui::success("Schema generation complete");
        Ok(())
    }
}
fn write_schema(path: &Path, schemas: &MetaMap) -> Outcome {
    validate_schema(schemas);
    crate::atomic_output::write_file(path, ".kagami-schema-", |file| {
        writeln!(file, "{}", norito::json::to_json_pretty(schemas)?)?;
        Ok(())
    })
    .wrap_err_with(|| format!("Failed to write schema to {}", path.display()))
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
    fn permission_output_matches_checked_in_schema() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("permission_token_schema.json");
        write_schema(&path, &iroha_schema_gen::build_permission_schemas()).unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            include_str!("../../../specs/references/permission_token_schema.json")
        );
    }

    #[test]
    fn rejects_overlapping_schema_paths_before_writing() {
        let directory = tempfile::tempdir().unwrap();
        let args = Args {
            genesis_out: Some(directory.path().join("output.json")),
            permissions_out: Some(directory.path().join("./output.json")),
        };
        let mut writer = BufWriter::new(Vec::new());
        let error = args.run(&mut writer).unwrap_err();
        assert!(error.to_string().contains("must be distinct"));
        assert!(writer.buffer().is_empty());
        assert!(!directory.path().join("output.json").exists());
    }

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
