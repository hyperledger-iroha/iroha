//! Bounded council-envelope content checks shared by gateway clients.
//!
//! Signatures here bind content only. The gateway's current native pin record,
//! retained envelope digest and governed council policy establish approval.

use std::collections::BTreeSet;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::{Algorithm, PublicKey, ed25519_parse_signature};
use norito::json::Value;
use sorafs_manifest::chunker_registry;

/// Maximum size of a council submission accepted by the native approval instruction.
pub const MAX_COUNCIL_ENVELOPE_BYTES: usize = 1024 * 1024;

/// Maximum decoded approval JSON that fits the gateway's 64 KiB base64 header.
pub const MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES: usize =
    super::MAX_MANIFEST_ENVELOPE_BASE64_BYTES / 4 * 3;

/// Signature-verified content bindings, without any council membership authority.
#[derive(Debug, PartialEq, Eq)]
pub struct ManifestApprovalEvidence {
    manifest_digest: [u8; 32],
    chunk_digest: [u8; 32],
    profile: String,
}

impl ManifestApprovalEvidence {
    /// Final canonical manifest digest authenticated by the signatures.
    pub fn manifest_digest(&self) -> &[u8; 32] {
        &self.manifest_digest
    }

    /// Chunk-plan commitment declared by the approval envelope.
    pub fn chunk_digest(&self) -> &[u8; 32] {
        &self.chunk_digest
    }

    /// Exact registered canonical chunker profile declared by the envelope.
    pub fn profile(&self) -> &str {
        &self.profile
    }
}

/// Verify bounded JSON and signatures, returning its content bindings.
///
/// This does not authenticate council membership, quorum or native approval.
pub fn verify_manifest_approval_envelope(bytes: &[u8]) -> Result<ManifestApprovalEvidence, String> {
    if bytes.is_empty() || bytes.len() > MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES {
        return Err(format!(
            "council-approval envelope must contain 1..={MAX_GATEWAY_APPROVAL_ENVELOPE_BYTES} bytes to fit the gateway header"
        ));
    }
    verify_council_submission(bytes, None)
}

/// Check a submission before publication, including the expected filename when supplied.
/// Native submissions may exceed the smaller transport header limit.
pub fn verify_council_submission(
    bytes: &[u8],
    expected_filename: Option<&str>,
) -> Result<ManifestApprovalEvidence, String> {
    if bytes.is_empty() || bytes.len() > MAX_COUNCIL_ENVELOPE_BYTES {
        return Err("council submission requires 1..=1048576 bytes".into());
    }
    let value: Value = norito::json::from_slice(bytes)
        .map_err(|error| format!("manifest envelope must be council-approval JSON: {error}"))?;
    let fields = value
        .as_object()
        .ok_or_else(|| "council-approval envelope must be a JSON object".to_owned())?;
    const ALLOWED: &[&str] = &[
        "chunk_digest_sha3_256",
        "manifest",
        "manifest_blake3",
        "profile",
        "profile_aliases",
        "signatures",
    ];
    if fields.keys().any(|name| !ALLOWED.contains(&name.as_str())) {
        return Err("unknown council-approval envelope field".into());
    }
    let manifest_digest = exact_hex::<32>(&value, "manifest_blake3")?;
    let chunk_digest = exact_hex::<32>(&value, "chunk_digest_sha3_256")?;
    let profile = fields
        .get("profile")
        .and_then(Value::as_str)
        .ok_or_else(|| "approval profile must be a string".to_owned())?;
    let descriptor = chunker_registry::lookup_by_handle(profile)
        .ok_or_else(|| "approval profile is not registered".to_owned())?;
    if profile
        != format!(
            "{}.{}@{}",
            descriptor.namespace, descriptor.name, descriptor.semver
        )
    {
        return Err("approval profile must be the exact canonical handle".into());
    }
    if let Some(name) = fields.get("manifest") {
        let name = name
            .as_str()
            .ok_or_else(|| "approval filename must be a string".to_owned())?;
        if name.is_empty()
            || name.len() > 255
            || name != name.trim()
            || name.chars().any(char::is_control)
        {
            return Err("approval filename must be canonical".into());
        }
        if let Some(expected) = expected_filename
            && expected != name
        {
            return Err(format!(
                "manifest signatures reference `{name}`, expected `{expected}`"
            ));
        }
    }
    if let Some(aliases) = fields.get("profile_aliases") {
        let aliases = aliases
            .as_array()
            .ok_or_else(|| "approval profile aliases must be an array".to_owned())?;
        if aliases.is_empty() || aliases.len() > 16 {
            return Err("approval profile aliases must contain 1..=16 entries".into());
        }
        let mut seen = BTreeSet::new();
        for alias in aliases {
            let alias = alias
                .as_str()
                .ok_or_else(|| "approval profile alias must be a string".to_owned())?;
            if !descriptor.aliases.contains(&alias) || !seen.insert(alias) {
                return Err("approval profile alias is unknown or repeated".into());
            }
        }
        if !seen.contains(profile) {
            return Err("approval profile aliases omit the canonical profile".into());
        }
    }
    let signatures = fields
        .get("signatures")
        .and_then(Value::as_array)
        .ok_or_else(|| "approval signatures must be an array".to_owned())?;
    if signatures.is_empty() || signatures.len() > 64 {
        return Err("approval must contain 1..=64 signatures".into());
    }
    let mut previous = None;
    for entry in signatures {
        let fields = entry
            .as_object()
            .ok_or_else(|| "approval signature must be an object".to_owned())?;
        if fields.keys().any(|name| {
            !["algorithm", "signature", "signer", "signer_multihash"].contains(&name.as_str())
        }) || fields.get("algorithm").and_then(Value::as_str) != Some("ed25519")
        {
            return Err("approval signature fields or algorithm are not canonical".into());
        }
        let signer = exact_hex::<32>(entry, "signer")?;
        if previous.is_some_and(|key| key >= signer) {
            return Err("approval signer keys must be distinct and ordered".into());
        }
        previous = Some(signer);
        let key = PublicKey::from_bytes(Algorithm::Ed25519, &signer)
            .map_err(|error| format!("invalid council signature signer: {error}"))?;
        let signature = exact_hex::<64>(entry, "signature")?;
        ed25519_parse_signature(&signature)
            .map_err(|error| format!("invalid council signature material: {error}"))?
            .verify(&key, &manifest_digest)
            .map_err(|error| {
                format!(
                    "approval signature does not authenticate the final manifest digest: {error}"
                )
            })?;
        if let Some(multihash) = fields.get("signer_multihash")
            && multihash.as_str() != Some(key.to_string().as_str())
        {
            return Err("approval signer multihash does not match its key".into());
        }
    }
    Ok(ManifestApprovalEvidence {
        manifest_digest,
        chunk_digest,
        profile: profile.to_owned(),
    })
}

/// Verify the envelope against the caller's independently established fetch bindings.
pub fn validate_manifest_approval_envelope(
    bytes: &[u8],
    manifest_digest: &[u8; 32],
    chunk_digest: &[u8; 32],
    profile: &str,
) -> Result<(), String> {
    let evidence = verify_manifest_approval_envelope(bytes)?;
    for (name, matches) in [
        (
            "manifest_blake3",
            &evidence.manifest_digest == manifest_digest,
        ),
        (
            "chunk_digest_sha3_256",
            &evidence.chunk_digest == chunk_digest,
        ),
        ("profile", evidence.profile == profile),
    ] {
        if !matches {
            return Err(format!(
                "council-approval `{name}` does not match the manifest"
            ));
        }
    }
    Ok(())
}

/// Decode a supplied approval header without changing its spelling or treating it as absent.
/// This only validates the transport encoding. The gateway still checks the signed content.
///
/// # Errors
/// Rejects empty, oversized or noncanonical standard base64.
pub fn decode_manifest_approval_base64(encoded: &str) -> Result<Vec<u8>, &'static str> {
    if encoded.is_empty() || encoded.len() > super::MAX_MANIFEST_ENVELOPE_BASE64_BYTES {
        return Err("manifest envelope must be non-empty and within the size limit");
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "manifest envelope must contain valid base64")?;
    if STANDARD.encode(&bytes) != encoded {
        return Err("manifest envelope must use canonical base64");
    }
    Ok(bytes)
}

/// Decode canonical bounded base64 and validate its exact approval JSON bytes.
///
/// The returned bytes must not be reserialized: native approval retains their digest.
pub fn decode_manifest_approval_envelope(
    encoded: &str,
    manifest_digest: &[u8; 32],
    chunk_digest: &[u8; 32],
    profile: &str,
) -> Result<Vec<u8>, String> {
    let bytes = decode_manifest_approval_base64(encoded)?;
    validate_manifest_approval_envelope(&bytes, manifest_digest, chunk_digest, profile)?;
    Ok(bytes)
}

fn exact_hex<const N: usize>(entry: &Value, name: &str) -> Result<[u8; N], String> {
    let value = entry
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("approval envelope lacks `{name}`"))?;
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!(
            "approval `{name}` must contain {N} bytes in lowercase hex"
        ));
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(value, &mut bytes)
        .map_err(|error| format!("invalid approval hex: {error}"))?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "approval_tests.rs"]
pub(super) mod tests;
