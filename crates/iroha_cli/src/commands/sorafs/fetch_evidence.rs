//! Bounded council-approval evidence and canonical root CIDs for gateway fetches.

use std::{fs::File, io::Read, path::Path};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use eyre::{Result, WrapErr as _, eyre};
use iroha_data_model::sorafs::pin_registry::ManifestRootCid;
use sorafs_car::gateway::{
    MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES, validate_manifest_approval_envelope,
};
use sorafs_manifest::ManifestV1;

// GatewayFetchConfig admits at most 64 KiB of base64 header bytes. Bound the
// file read before parsing, and retain the exact approved JSON representation.
const MAX_ENVELOPE_BYTES: usize = MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES;

pub(super) fn resolve_manifest_root_cid(
    manifest: &ManifestV1,
    supplied: Option<&str>,
) -> Result<String> {
    let root = ManifestRootCid::try_from_slice(&manifest.root_cid)
        .wrap_err("manifest root CID is not canonical")?;
    let canonical = hex::encode(root.as_bytes());
    if let Some(supplied) = supplied
        && supplied != canonical
    {
        return Err(eyre!(
            "--manifest-cid must equal the manifest's canonical 36-byte CIDv1 in lowercase hex ({canonical})"
        ));
    }
    Ok(canonical)
}

pub(super) fn load_manifest_envelope(path: &Path, manifest: &ManifestV1) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .wrap_err_with(|| {
            format!(
                "failed to open council-approval envelope `{}`",
                path.display()
            )
        })?
        .take((MAX_ENVELOPE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .wrap_err("failed to read council-approval envelope")?;
    validate_manifest_envelope(&bytes, manifest)?;
    // Never reserialize: native approval retains BLAKE3 of these exact bytes.
    Ok(STANDARD.encode(bytes))
}

// This proves format, manifest binding and signatures only. The gateway's
// current pin record and governed approval establish signer authority.
fn validate_manifest_envelope(bytes: &[u8], manifest: &ManifestV1) -> Result<()> {
    let digest = manifest.digest().wrap_err("failed to hash manifest")?;
    let profile = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    validate_manifest_approval_envelope(
        bytes,
        digest.as_bytes(),
        &manifest.chunk_digest_sha3_256,
        &profile,
    )
    .map_err(|error| eyre!(error))
}

#[cfg(test)]
#[path = "fetch_evidence_tests.rs"]
mod tests;
