//! Keep manifest payloads, root CIDs and exact council-approval evidence distinct.

use iroha_data_model::sorafs::pin_registry::ManifestRootCid;
use norito::json::Value;
use sorafs_car::gateway::{GatewayFetchConfig, decode_manifest_approval_envelope};

pub(super) fn gateway_config(
    manifest_id: &str,
    chunker_handle: &str,
    chunk_digest: &[u8; 32],
    approval_b64: Option<&str>,
    supplied_cid: Option<&str>,
    report: Option<&Value>,
) -> Result<GatewayFetchConfig, String> {
    let mut manifest_digest = [0; 32];
    hex::decode_to_slice(manifest_id, &mut manifest_digest)
        .map_err(|error| format!("invalid manifest digest: {error}"))?;
    if let Some(approval) = approval_b64 {
        decode_manifest_approval_envelope(
            approval,
            &manifest_digest,
            chunk_digest,
            chunker_handle,
        )?;
    }
    if let Some(cid) = supplied_cid {
        sorafs_car::gateway::validate_gateway_manifest_cid_hex(cid)
            .map_err(|_| "--manifest-cid must be a canonical 36-byte CIDv1 in lowercase hex")?;
    }
    let manifest_cid = if let Some(report) = report {
        let encoded = report
            .get("manifest_b64")
            .and_then(Value::as_str)
            .ok_or_else(|| "manifest report requires canonical `manifest_b64`".to_owned())?;
        let manifest = sorafs_manifest::decode_manifest_v1_base64_canonical(encoded)
            .map_err(|error| format!("invalid manifest report: {error}"))?;
        if hex::encode(
            manifest
                .digest()
                .map_err(|error| error.to_string())?
                .as_bytes(),
        ) != manifest_id
        {
            return Err("manifest report digest differs from --manifest-id".into());
        }
        if format!(
            "{}.{}@{}",
            manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
        ) != chunker_handle
        {
            return Err("manifest report chunker differs from the fetch plan".into());
        }
        if manifest.chunk_digest_sha3_256 != *chunk_digest {
            return Err("manifest report chunk digest differs from the fetch plan".into());
        }
        let root = ManifestRootCid::try_from_slice(&manifest.root_cid)
            .map_err(|error| format!("manifest report root CID is not canonical: {error}"))?;
        let root = hex::encode(root.as_bytes());
        if supplied_cid.is_some_and(|supplied| supplied != root) {
            return Err("--manifest-cid differs from the manifest report root CID".into());
        }
        Some(root)
    } else {
        supplied_cid.map(str::to_owned)
    };
    Ok(GatewayFetchConfig {
        manifest_id_hex: manifest_id.to_owned(),
        chunker_handle: chunker_handle.to_owned(),
        // A raw manifest report is never evidence of governed council approval.
        manifest_envelope_b64: approval_b64.map(str::to_owned),
        expected_manifest_cid_hex: manifest_cid,
        client_id: None,
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    })
}

#[cfg(test)]
#[path = "fetch_context_tests.rs"]
mod tests;
