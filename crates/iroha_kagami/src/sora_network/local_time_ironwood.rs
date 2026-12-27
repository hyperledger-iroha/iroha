//! Original deployment pins for a disposable Time and Ironwood network.
//! Derive both pins from the selected release, independently of any Torii response.

use std::path::Path;

use color_eyre::eyre::{Result, eyre};
use iroha_core::runtime::{catalog::local_time_ironwood_genesis_v1, keyed_state, release_catalog};
use iroha_core_privacy::{
    ironwood_state_rows::IronwoodStateSchemaV1, privacy_profiles::compiled_privacy_profile_v1,
};
use iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1;
use iroha_fs::{PrivateDirectory, PublishMode};

/// Bind the compiled verifier using the wallet worker's v1 framing and field order.
fn compiled_profile_digest() -> Result<[u8; 32]> {
    let protocol = PrivacyRuntimeProtocolIdV1::IronwoodHalo2ActionsV1;
    let profile = compiled_privacy_profile_v1(protocol).map_err(|error| eyre!("{error}"))?;
    let label = protocol.canonical_label().as_bytes();
    let mut frame = b"iroha-privacy-compiled-profile-binding-v1\0".to_vec();
    frame.extend_from_slice(&u16::try_from(label.len())?.to_be_bytes());
    frame.extend_from_slice(label);
    frame.extend_from_slice(profile.parameter_id.as_bytes());
    frame.extend_from_slice(profile.parameter_digest.as_bytes());
    frame.extend_from_slice(profile.verifier_digest.as_bytes());
    frame.extend_from_slice(profile.statement_schema_digest.as_bytes());
    frame.extend_from_slice(profile.engine_manifest_digest.as_bytes());
    Ok(iroha_crypto::sha256(frame))
}

/// Export the exact canonical keyed State schema consumed by the native wallet reader.
pub(super) fn write_verification_bundle(path: &Path) -> Result<()> {
    let (_, selection) = local_time_ironwood_genesis_v1()?;
    let definitions = &release_catalog()?.definitions;
    let storage = selection
        .installed_storage
        .iter()
        .map(|id| definitions[id].clone())
        .collect::<Vec<_>>();
    let bundle = norito::encode_canonical(&(selection.clone(), storage))?;
    let digest = keyed_state::schema_digest(selection).map_err(|error| eyre!(error))?;
    IronwoodStateSchemaV1::from_bundle(&bundle, digest).map_err(|error| eyre!("{error}"))?;
    let profile = compiled_profile_digest()?;
    let pins = norito::json::to_json(&norito::json!({
        "schema_hash_hex": (hex::encode(digest)),
        "compiled_profile_digest_hex": (hex::encode(profile))
    }))?;
    let directory = PrivateDirectory::open(path)?;
    directory.write_atomic("ironwood-state-schema.nrt", &bundle, PublishMode::CreateNew)?;
    directory.write_atomic(
        "ironwood-local.json",
        pins.as_bytes(),
        PublishMode::CreateNew,
    )?;
    Ok(())
}
