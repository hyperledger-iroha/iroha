//! Exact signed application/runtime originals authenticated under independent application trust.

use super::*;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use iroha_core_zk::kagemusha_wallet_artifacts_v1::producer_inventory::spartan::ReleasePins as SpartanReleasePins;
use iroha_crypto::{Algorithm, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    sumeragi_finality::{FinalityValidator, SumeragiFinalityVerifier, authenticated_genesis},
};
use norito::json::{Map, Value};

mod runtime_trust;
mod session;
use runtime_trust::ApplicationReleaseV1;
pub use runtime_trust::bind_native_wallet_issuer;
mod universal;
pub(crate) use session::Session;

#[derive(Clone, Copy)]
pub(super) struct FinancialSelection {
    pub pack_identity: BlobV1,
    pub catalog_identity: BlobV1,
    pub producer_catalog_digest: [u8; 32],
    pub transport_identity: BlobV1,
}

impl FinancialSelection {
    pub(super) fn original(&self) -> Result<Vec<u8>> {
        // Compare an original to the genuine producer's exact canonical DATA frame.
        // This expected frame is never published, used as proof or given ownership.
        let blob = |value: BlobV1| norito::json!({"bytes":(value.bytes), "sha256":(hex::encode(value.sha256))});
        let value = norito::json!({"schema":("iroha.kagemusha.wallet-financial-originals.v1"),
            "verifierPack":(blob(self.pack_identity)), "producerInventory":(blob(self.catalog_identity)),
            "transport":(blob(self.transport_identity)), "producerCatalogDigest":(hex::encode(self.producer_catalog_digest))});
        let mut bytes = norito::json::to_json_bounded(&value, ENVELOPE_MAX - 1)
            .map_err(|_| invalid())?
            .into_bytes();
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// The signed release's explicit Spartan profile. Its four carrier pins never reach the
/// retained wallet graph loader. The registered asset and the manifest pin are named by the
/// release independently of the carrier that must reproduce them.
#[derive(Clone, Copy)]
pub(super) struct SpartanSelection {
    /// Exact identities of the carrier's pack, inventory, catalog digest and transport.
    pub release: SpartanReleasePins,
    /// Optional independent digest of a canonical five-program ledger installation.
    pub installation_sha256: Option<[u8; 32]>,
    /// Digest of the asset authenticated by native ledger registration.
    pub asset: [u8; 32],
    /// Separately selected digest of the signed parameter manifest.
    pub manifest_digest: [u8; 32],
}

struct RetainedBaseOriginals {
    _app_manifest: Box<[u8]>,
    _envelope: Box<[u8]>,
    _wallet_runtime: Box<[u8]>,
    _signed_genesis: Box<[u8]>,
}

/// Authenticated application/root and shared financial selection, independent of any asset.
/// Construction stays inside signed release intake; it grants no enrollment or wallet authority.
pub(super) struct AuthenticatedBase {
    _originals: RetainedBaseOriginals,
    pub financial: Option<FinancialSelection>,
    pub scheme: KagemushaWalletSchemeV1,
    pub artifact_certificate: Vec<u8>,
    pub artifact_manifest: Vec<u8>,
    pub installation: InstallationV1,
    pub genesis: Arc<SumeragiFinalityVerifier>,
}

pub(super) struct Selection {
    pub(super) base: Arc<AuthenticatedBase>,
    /// Present only when the signed release explicitly names the Spartan profile.
    pub(super) spartan: Option<SpartanSelection>,
    // Hold the authenticated registration and the exact source that proved it.
    _registration: Box<
        iroha_core_zk::kagemusha_wallet_registration_v1::FinalizedKagemushaWalletRegistrationV1,
    >,
    _source: Box<[u8]>,
    pub asset: KagemushaWalletAssetScopeV1,
    pub asset_original: Vec<u8>,
    pub android_app_policy: [u8; 32],
    android_enrollment: (
        KagemushaWalletAppPolicyV1,
        KagemushaWalletEnrollmentPolicyV1,
    ),
    apple_enrollment: (
        KagemushaWalletAppPolicyV1,
        KagemushaWalletEnrollmentPolicyV1,
    ),
    enrollment_certificate: KagemushaWalletSignerCertificateV1,
    fi_sessions: Vec<session::FiAuthority>,
    pub apple_app_policy: [u8; 32],
}

impl Selection {
    /// The exact rooted Enrollment-role certificate of this signed selection. It is the
    /// only issuer an installed owner verifies an enrollment result against; a caller's
    /// original never supplies one.
    pub(super) fn enrollment_certificate(&self) -> &KagemushaWalletSignerCertificateV1 {
        &self.enrollment_certificate
    }
}

fn invalid() -> Failure {
    Failure::code(INVALID)
}
pub(super) fn bounded(bytes: &[u8], maximum: usize) -> Result<&[u8]> {
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(invalid());
    }
    Ok(bytes)
}
fn safe_numbers(value: &Value) -> Result<()> {
    match value {
        Value::Number(number) => {
            if !number
                .as_i64()
                .is_some_and(|v| (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&v))
                && number.as_u64().is_none_or(|v| v > 9_007_199_254_740_991)
            {
                return Err(invalid());
            }
        }
        Value::Array(values) => {
            for v in values {
                safe_numbers(v)?;
            }
        }
        Value::Object(values) => {
            for (key, v) in values {
                // The maintained schema uses ASCII property names. This keeps Native's sorted
                // writer identical to the maintained ECMAScript canonical writer.
                if !key.is_ascii() {
                    return Err(invalid());
                }
                safe_numbers(v)?;
            }
        }
        _ => {}
    }
    Ok(())
}
pub(super) fn json(bytes: &[u8], maximum: usize, canonical: bool) -> Result<Value> {
    bounded(bytes, maximum)?;
    let limits = norito::json::JsonPreflightLimits::new(
        maximum, 65_536, maximum, maximum, maximum, 16_384, 32_768, 32_768, 65_536, 32,
    );
    norito::json::preflight_slice(bytes, limits).map_err(|_| invalid())?;
    let value = norito::json::from_slice(bytes).map_err(|_| invalid())?;
    safe_numbers(&value)?;
    if canonical {
        let mut original = norito::json::to_json_bounded(&value, maximum.saturating_sub(1))
            .map_err(|_| invalid())?
            .into_bytes();
        original.push(b'\n');
        if original != bytes {
            return Err(invalid());
        }
    }
    Ok(value)
}
fn object(value: &Value) -> Result<&Map> {
    value.as_object().ok_or(invalid())
}
pub(super) fn exact<'a>(value: &'a Value, fields: &[&str]) -> Result<&'a Map> {
    let value = object(value)?;
    if value.len() != fields.len() || fields.iter().any(|key| !value.contains_key(*key)) {
        return Err(invalid());
    }
    Ok(value)
}
fn field<'a>(map: &'a Map, key: &str) -> Result<&'a Value> {
    map.get(key).ok_or(invalid())
}
pub(super) fn text<'a>(map: &'a Map, key: &str) -> Result<&'a str> {
    field(map, key)?.as_str().ok_or(invalid())
}
pub(super) fn sha(value: &str) -> Result<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
    {
        return Err(invalid());
    }
    let value: [u8; 32] = hex::decode(value)
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())?;
    if value == [0; 32] {
        return Err(invalid());
    }
    Ok(value)
}
fn raw(map: &Map, key: &str, maximum: usize) -> Result<Vec<u8>> {
    let value = text(map, key)?;
    if value.is_empty() || value.len() > maximum.div_ceil(3) * 4 {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(value).map_err(|_| invalid())?;
    bounded(&bytes, maximum)?;
    if STANDARD.encode(&bytes) != value {
        return Err(invalid());
    }
    Ok(bytes)
}
/// The Apple App Attestation root pin of an Apple policy. Android policies pin roots by SPKI
/// in their root set and select no root DER original.
pub(super) fn apple_root_pin(policy: &KagemushaWalletEnrollmentPolicyV1) -> Result<[u8; 32]> {
    match &policy.platform {
        KagemushaWalletEnrollmentPlatformV1::Apple {
            attestation_root_sha256,
        } => Ok(*attestation_root_sha256),
        KagemushaWalletEnrollmentPlatformV1::Android { .. } => Err(invalid()),
    }
}
/// Unknown and unqualified vendor adapter identifiers fail configuration (policy spec).
pub(super) fn require_qualified_adapters(
    platform: &KagemushaWalletEnrollmentPlatformV1,
) -> Result<()> {
    iroha_core_zk::kagemusha_wallet_enrollment_v1::issuer_worker::require_qualified_android_adapters_v1(
        platform,
    )
    .map_err(|_| invalid())
}
fn signed_app(trust: &ApplicationReleaseV1, manifest: &[u8], envelope: &[u8]) -> Result<Value> {
    const SCHEMA: &str = "iroha.kagemusha.wallet-application-release-signature.v1";
    const DOMAIN: &str = "iroha.kagemusha.wallet-application-release.v1";
    bounded(manifest, APP_MANIFEST_MAX)?;
    let signature = json(envelope, ENVELOPE_MAX, true)?;
    let signature = exact(
        &signature,
        &[
            "schema",
            "algorithm",
            "domain",
            "keyId",
            "manifestSha256",
            "signatureBase64",
        ],
    )?;
    let (algorithm, public) = trust.issuer.to_bytes();
    if algorithm != Algorithm::Ed25519
        || public == [0; 32]
        || text(signature, "schema")? != SCHEMA
        || text(signature, "algorithm")? != "ed25519"
        || text(signature, "domain")? != DOMAIN
        || text(signature, "keyId")? != format!("sha256:{}", hex::encode(BlobV1::of(public).sha256))
        || sha(text(signature, "manifestSha256")?)? != BlobV1::of(manifest).sha256
    {
        return Err(invalid());
    }
    let encoded = text(signature, "signatureBase64")?;
    if encoded.len() != STANDARD.encode([0_u8; 64]).len() {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    if bytes.len() != 64 || STANDARD.encode(&bytes) != encoded {
        return Err(invalid());
    }
    let mut message = Vec::with_capacity(DOMAIN.len() + 1 + manifest.len());
    message.extend_from_slice(DOMAIN.as_bytes());
    message.push(0);
    message.extend_from_slice(manifest);
    Signature::from_bytes(&bytes)
        .verify(&trust.issuer, &message)
        .map_err(|_| invalid())?;
    let document = json(manifest, APP_MANIFEST_MAX, true)?;
    universal::application(&document)?;
    Ok(document)
}

impl std::ops::Deref for Selection {
    type Target = AuthenticatedBase;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl AuthenticatedBase {
    pub(super) fn require_producer_selection(
        &self,
        installed: &InstalledVerifierPackV1,
    ) -> Result<()> {
        let financial = self.financial.as_ref().ok_or_else(invalid)?;
        if installed.originals().producer_catalog_digest != financial.producer_catalog_digest {
            return Err(invalid());
        }
        Ok(())
    }
    pub(super) fn require_transport_selection(&self, bytes: &[u8]) -> Result<()> {
        let financial = self.financial.as_ref().ok_or_else(invalid)?;
        if BlobV1::of(bytes) != financial.transport_identity {
            return Err(invalid());
        }
        Ok(())
    }
}

impl Selection {
    pub(super) fn installed(input: &RuntimeOriginals<'_>) -> Result<Self> {
        let issuer = runtime_trust::INSTALLED
            .get()
            .ok_or(Failure::code(ARTIFACTS_UNAVAILABLE))?;
        Self::load(issuer, input)
    }

    fn load(trust: &ApplicationReleaseV1, input: &RuntimeOriginals<'_>) -> Result<Self> {
        input.validate_bounds()?;
        let document = signed_app(trust, input.app_manifest, input.envelope)?;
        universal::load(&document, input)
    }
}

#[cfg(test)]
mod tests;
