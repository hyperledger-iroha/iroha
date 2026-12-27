//! Export the native State table directory of an independently pinned keyed deployment bundle.
//!
//! Run `makoto_keyed_directory BUNDLE SCHEMA_HEX > directory`. Obtain the 32-byte schema
//! digest independently of the bundle. Output uses the canonical directory byte encoding
//! consumed by the Makoto observer's keyed lookup verifier.

use std::{
    env,
    error::Error,
    fs::File,
    io::{self, Read, Write},
};

use iroha::data_model::sumeragi_finality::SelectedStateSchemaV1;

const MAX_BUNDLE_BYTES: usize = 16 * 1024 * 1024;
const USAGE: &str = "usage: makoto_keyed_directory BUNDLE SCHEMA_HEX";

fn directory(input: impl Read, pin: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut digest = [0u8; 32];
    hex::decode_to_slice(pin, &mut digest)?;
    let mut bytes = Vec::new();
    input
        .take(MAX_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BUNDLE_BYTES {
        return Err("keyed schema bundle exceeds 16 MiB".into());
    }
    Ok(SelectedStateSchemaV1::from_bundle(&bytes, digest)?.canonical_bytes())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or(USAGE)?;
    let pin = args.next().ok_or(USAGE)?;
    if args.next().is_some() {
        return Err(USAGE.into());
    }
    let bytes = directory(File::open(path)?, pin.to_str().ok_or(USAGE)?)?;
    io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha::data_model::runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionId, ProjectionV1, RootSelectionV1, SchemaV1,
            StorageDescriptorV1, StorageShapeV1,
        },
        keyed_state::profile_id,
    };
    use std::collections::BTreeMap;

    #[test]
    fn exact_bundle_requires_its_independent_digest() {
        let entry = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            namespace: "world.cell".into(),
            shape: StorageShapeV1::Cell,
            value: SchemaV1::Codec("norito:u8@0.0.2".into()),
            initial: None,
            invariants: [1; 32],
            projection: ProjectionV1::BareNorito,
        });
        let id = entry.id().unwrap();
        let selection = RootSelectionV1 {
            kernel: DefinitionId([1; 32]),
            commitment_profile: profile_id(),
            services_profile: DefinitionId([2; 32]),
            installed_storage: vec![id],
            active: vec![],
            bindings: vec![],
            restrictions: vec![],
            completion_closures: vec![],
        };
        let expected = SelectedStateSchemaV1::from_selection(
            &selection,
            &BTreeMap::from([(id, entry.clone())]),
        )
        .unwrap();
        let frame = norito::encode_canonical(&(selection, vec![entry])).unwrap();
        let pin = hex::encode(expected.digest());
        assert_eq!(
            directory(frame.as_slice(), &pin).unwrap(),
            expected.canonical_bytes()
        );
        assert!(directory(frame.as_slice(), &hex::encode([0u8; 32])).is_err());
        assert!(directory(frame.as_slice(), "bad").is_err());
        assert!(directory(&frame[..frame.len() - 1], &pin).is_err());
        assert!(directory(io::repeat(0), &pin).is_err());
    }
}
