//! Native projection of the whole authenticated BOI v1 application original.
//!
//! Core's service admission stays with Core. This module binds
//! only the fields consumed by this installation owner; all other signed fields
//! remain retained DATA and cannot grant a monetary or service capability.

use super::boi_registry::*;
use super::*;
use std::collections::BTreeSet;

// The cutover removed `firstDeviceAuthentication` (Google sign-up key, OAuth client and Play
// Integrity project), the retail OTP `authentication` policy and the retail stage anchor
// authority (Core verifies native checkpoint-rooted finality). They are refused, not ignored.
const APP_FIELDS: &[&str] = &[
    "schema",
    "environment",
    "generatedAt",
    "ledger",
    "consensus",
    "digitalShekel",
    "routing",
    "feeSponsor",
    "contracts",
    "authorities",
    "services",
    "enrollment",
    "participants",
    "walletRuntime",
    "evidence",
];

pub(super) fn application(document: &Value) -> Result<&Map> {
    // The retired retailPolicy field is forbidden, including null or signed offers.
    let app = exact(document, APP_FIELDS)?;
    if text(app, "schema")? != "boi.taira-app-runtime-manifest.v1"
        || text(app, "environment")? != BOI_ENVIRONMENT
    {
        return Err(invalid());
    }
    // Validate the closed outer envelope while leaving unrelated Core policies as
    // authenticated originals, not a second interpretation of Core authority.
    for name in ["feeSponsor", "enrollment", "evidence"] {
        object(field(app, name)?)?;
    }
    for name in ["contracts", "authorities"] {
        if field(app, name)?.as_array().is_none() {
            return Err(invalid());
        }
    }
    let timestamp = text(app, "generatedAt")?.as_bytes();
    if timestamp.len() != 20
        || timestamp.iter().enumerate().any(|(i, b)| match i {
            4 | 7 => *b != b'-',
            10 => *b != b'T',
            13 | 16 => *b != b':',
            19 => *b != b'Z',
            _ => !b.is_ascii_digit(),
        })
    {
        return Err(invalid());
    }
    let decimal = |start: usize, end: usize| {
        timestamp[start..end]
            .iter()
            .fold(0u32, |value, digit| value * 10 + u32::from(digit - b'0'))
    };
    let year = decimal(0, 4);
    let month = decimal(5, 7);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return Err(invalid()),
    };
    if !(1..=days).contains(&decimal(8, 10))
        || decimal(11, 13) > 23
        || decimal(14, 16) > 59
        || decimal(17, 19) > 59
    {
        return Err(invalid());
    }
    let ledger = exact(
        field(app, "ledger")?,
        &[
            "toriiUrl",
            "networkId",
            "networkPrefix",
            "chainId",
            "irohaSourceCommit",
            "irohaBuildSha256",
        ],
    )?;
    let commit = text(ledger, "irohaSourceCommit")?;
    if text(ledger, "toriiUrl")? != BOI_TORII_URL
        || field(ledger, "networkPrefix")?.as_u64() != Some(u64::from(BOI_ADDRESS_PREFIX))
        || text(ledger, "chainId")? != BOI_CHAIN_ID
        || commit.len() != 40
        || commit.bytes().all(|byte| byte == b'0')
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid());
    }
    sha(text(ledger, "irohaBuildSha256")?)?;
    asset(app)?;
    services(app)?;
    participants(app)?;
    enrollment_routes(app)?;
    let consensus = object(field(app, "consensus")?)?;
    let validators = field(consensus, "validators")?
        .as_array()
        .ok_or(invalid())?;
    if validators.len() != BOI_VALIDATOR_BASES.len() {
        return Err(invalid());
    }
    let mut peers = BTreeSet::new();
    let mut nodes = BTreeSet::new();
    for (row, base) in validators.iter().zip(BOI_VALIDATOR_BASES) {
        let row = exact(
            row,
            &[
                "peerId",
                "directToriiUrl",
                "nodeFingerprint",
                "buildFingerprint",
                "configFingerprint",
            ],
        )?;
        if text(row, "directToriiUrl")? != base
            || !peers.insert(text(row, "peerId")?)
            || !nodes.insert(sha(text(row, "nodeFingerprint")?)?)
        {
            return Err(invalid());
        }
        for name in ["buildFingerprint", "configFingerprint"] {
            sha(text(row, name)?)?;
        }
    }
    Ok(app)
}

pub(super) fn asset(app: &Map) -> Result<&Map> {
    let asset = exact(
        field(app, "digitalShekel")?,
        &[
            "assetAlias",
            "assetDefinitionId",
            "name",
            "isoCurrency",
            "symbol",
            "scale",
            "owningDomain",
            "owningDataspace",
            "balanceScopePolicy",
            "physicalLaneId",
            "physicalLaneAlias",
            "physicalDataspaceId",
            "physicalDataspaceAlias",
            "registrationTransactionHash",
        ],
    )?;
    if text(asset, "assetAlias")? != BOI_ASSET_ALIAS
        || field(asset, "scale")?.as_u64() != Some(u64::from(BOI_ASSET_SCALE))
        || text(asset, "owningDomain")? != BOI_OWNING_DOMAIN
        || text(asset, "name")? != BOI_ASSET_NAME
        || text(asset, "isoCurrency")? != BOI_ASSET_ISO_CURRENCY
        || text(asset, "symbol")? != "₪"
        || text(asset, "owningDataspace")? != BOI_DATASPACE_ID_TEXT
        || text(asset, "balanceScopePolicy")? != BOI_BALANCE_POLICY
        || field(asset, "physicalLaneId")?.as_u64() != Some(u64::from(BOI_LANE_ID))
        || text(asset, "physicalLaneAlias")? != BOI_DATASPACE_ALIAS
        || text(asset, "physicalDataspaceId")? != BOI_DATASPACE_ID_TEXT
        || text(asset, "physicalDataspaceAlias")? != BOI_DATASPACE_ALIAS
    {
        return Err(invalid());
    }
    // The signed release selects the current registered asset. Selection::load
    // additionally binds it to the exact canonical Native asset original.
    AssetDefinitionId::from_str(text(asset, "assetDefinitionId")?).map_err(|_| invalid())?;
    if field(asset, "owningDataspace")? != field(asset, "physicalDataspaceId")? {
        return Err(invalid());
    }
    sha(text(asset, "registrationTransactionHash")?)?;
    let routing = exact(
        field(app, "routing")?,
        &[
            "physicalLaneId",
            "physicalLaneAlias",
            "physicalDataspaceId",
            "physicalDataspaceAlias",
            "centralAliasScope",
            "participantAliasScopes",
        ],
    )?;
    for name in [
        "physicalLaneId",
        "physicalLaneAlias",
        "physicalDataspaceId",
        "physicalDataspaceAlias",
    ] {
        if field(asset, name)? != field(routing, name)? {
            return Err(invalid());
        }
    }
    if text(routing, "centralAliasScope")? != BOI_CENTRAL_ALIAS_SCOPE {
        return Err(invalid());
    }
    let scopes = field(routing, "participantAliasScopes")?
        .as_array()
        .ok_or(invalid())?;
    if scopes.len() != BOI_PARTICIPANTS.len()
        || scopes
            .iter()
            .zip(BOI_PARTICIPANTS)
            .any(|(scope, bank)| scope.as_str() != Some(bank.alias_scope))
    {
        return Err(invalid());
    }
    Ok(asset)
}

fn services(app: &Map) -> Result<()> {
    let expected = [
        ("publicSiteUrl", "https://digital-shekel.soramitsu.io"),
        ("operationsPortalUrl", "https://boi.soramitsu.io"),
        ("participantPortalUrl", "https://boi-banks.soramitsu.io"),
        ("coreApiUrl", "https://boi-core.soramitsu.io/boi"),
        (
            "operatorApiUrl",
            "https://boi-core.soramitsu.io/boi/operator",
        ),
        ("explorerUrl", "https://explorer-boi.soramitsu.io"),
        (
            "androidApkUrl",
            "https://boi.soramitsu.io/downloads/android/digital-shekel.apk",
        ),
    ];
    let mut fields: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
    fields.push("walletArtifactsUrl");
    let services = exact(field(app, "services")?, &fields)?;
    for (name, value) in expected {
        if text(services, name)? != value {
            return Err(invalid());
        }
    }
    // A signed generation is one path segment, never a caller-selected origin.
    let generation = text(services, "walletArtifactsUrl")?
        .strip_prefix("https://boi.soramitsu.io/wallet-artifacts/")
        .and_then(|s| s.strip_suffix('/'))
        .ok_or(invalid())?;
    if generation.is_empty()
        || generation.len() > 64
        || !generation.as_bytes()[0].is_ascii_alphanumeric()
        || !generation
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err(invalid());
    }
    Ok(())
}

fn participants(app: &Map) -> Result<()> {
    let rows = field(app, "participants")?.as_array().ok_or(invalid())?;
    if rows.len() != BOI_PARTICIPANTS.len() {
        return Err(invalid());
    }
    let mut accounts = BTreeSet::new();
    for (row, bank) in rows.iter().zip(BOI_PARTICIPANTS) {
        let row = exact(
            row,
            &[
                "id",
                "ordinal",
                "aliasScope",
                "displayName",
                "legalName",
                "brandColorHex",
                "portalUrl",
                "coreApiUrl",
                "operatorApiUrl",
                "kycVaultUrl",
                "sessionIssuer",
                "sessionAudience",
                "kagemushaIssuer",
                "settlementAccountId",
                "runtimeAccountId",
                "enrollmentAccountId",
            ],
        )?;
        for (name, value) in [
            ("id", bank.id),
            ("aliasScope", bank.alias_scope),
            ("portalUrl", bank.portal_url),
            ("coreApiUrl", bank.core_api_url),
            ("operatorApiUrl", bank.operator_api_url),
            ("kycVaultUrl", bank.kyc_vault_url),
            ("sessionIssuer", bank.session_issuer),
            ("sessionAudience", bank.session_audience),
        ] {
            if text(row, name)? != value {
                return Err(invalid());
            }
        }
        if field(row, "ordinal")?.as_u64() != Some(u64::from(bank.ordinal))
            || field(row, "kagemushaIssuer")?.as_bool() != Some(bank.kagemusha_issuer)
        {
            return Err(invalid());
        }
        // Display strings remain authenticated DATA, never enrollment authority.
        let names = exact(field(row, "displayName")?, &["en", "he", "ar", "ja"])?;
        for language in ["en", "he", "ar", "ja"] {
            text(names, language)?;
        }
        text(row, "legalName")?;
        text(row, "brandColorHex")?;
        for name in [
            "settlementAccountId",
            "runtimeAccountId",
            "enrollmentAccountId",
        ] {
            let account = iroha_data_model::account::address::AccountAddress::parse_encoded(
                text(row, name)?,
                Some(BOI_ADDRESS_PREFIX),
            )
            .and_then(|address| address.to_account_id())
            .map_err(|_| invalid())?;
            if !accounts.insert(account) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn enrollment_routes(app: &Map) -> Result<()> {
    let enrollment = object(field(app, "enrollment")?)?;
    let routes = exact(
        field(enrollment, "stageRoutes")?,
        &[
            "accountSetup",
            "uaidBindingManifest",
            "feeSponsorEnrollment",
            "bankReadGrant",
        ],
    )?;
    for name in [
        "accountSetup",
        "uaidBindingManifest",
        "feeSponsorEnrollment",
        "bankReadGrant",
    ] {
        let row = exact(field(routes, name)?, &["laneId", "physicalDataspaceId"])?;
        let home = matches!(name, "uaidBindingManifest" | "bankReadGrant");
        if field(row, "laneId")?.as_u64() != Some(if home { u64::from(BOI_LANE_ID) } else { 0 })
            || text(row, "physicalDataspaceId")? != if home { BOI_DATASPACE_ID_TEXT } else { "0" }
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn financial(value: &Value, input: &RuntimeOriginals<'_>) -> Result<Option<FinancialSelection>> {
    if matches!(value, Value::Null) {
        if !input.verifier_pack.is_empty()
            || !input.producer_inventory.is_empty()
            || !input.originals_root.is_empty()
        {
            return Err(invalid());
        }
        return Ok(None);
    }
    if input.verifier_pack.is_empty()
        || input.producer_inventory.is_empty()
        || input.originals_root.is_empty()
    {
        return Err(invalid()); // Signed full selection cannot be downgraded to initial absence.
    }
    let record = exact(
        value,
        &[
            "schema",
            "verifierPack",
            "producerInventory",
            "transport",
            "producerCatalogDigest",
        ],
    )?;
    if text(record, "schema")? != "iroha.kagemusha.wallet-financial-originals.v1" {
        return Err(invalid());
    }
    let pack = blob(field(record, "verifierPack")?, VERIFIER_PACK_MAX_BYTES_V1)?;
    let catalog = blob(field(record, "producerInventory")?, CATALOG_MAX_BYTES_V1)?;
    let transport = blob(field(record, "transport")?, 32 * 1024 * 1024)?;
    if !input.verifier_pack.is_empty()
        && (pack != BlobV1::of(input.verifier_pack)
            || catalog != BlobV1::of(input.producer_inventory))
    {
        return Err(invalid());
    }
    Ok(Some(FinancialSelection {
        pack_identity: pack,
        catalog_identity: catalog,
        producer_catalog_digest: sha(text(record, "producerCatalogDigest")?)?,
        transport_identity: transport,
    }))
}
/// Both carrier identities are signed by BOI. Existing wallets can keep presenting the
/// retained graph even when an independently pinned fresh generation is available.
pub(super) struct WalletRelease {
    pub(super) digest: [u8; 32],
    pub(super) financial: Option<FinancialSelection>,
    pub(super) spartan: Option<([u8; 32], SpartanSelection)>,
    pub(super) previous_enrollment_releases: Vec<[u8; 32]>,
}

fn previous_enrollment_releases(value: Option<&Value>, current: [u8; 32]) -> Result<Vec<[u8; 32]>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let rows = value.as_array().ok_or(invalid())?;
    if !(1..=8).contains(&rows.len()) {
        return Err(invalid());
    }
    let mut previous = Vec::with_capacity(rows.len());
    for row in rows {
        let hash = sha(row.as_str().ok_or(invalid())?)?;
        if hash == current || previous.last().is_some_and(|last| *last >= hash) {
            return Err(invalid());
        }
        previous.push(hash);
    }
    Ok(previous)
}
pub(super) fn require_runtime(app: &Map, input: &RuntimeOriginals<'_>) -> Result<WalletRelease> {
    let value = field(app, "walletRuntime")?;
    let mut keys = vec![
        "schema",
        "currentRuntimeSha256",
        "financialOriginals",
        "feeSponsor",
    ];
    let pin = object(value)?;
    let previous = pin.get("previousEnrollmentReleases");
    if previous.is_some() {
        keys.push("previousEnrollmentReleases");
    }
    let previous = previous_enrollment_releases(previous, BlobV1::of(input.app_manifest).sha256)?;
    let companion = pin.get("spartan");
    if companion.is_some() {
        keys.push("spartan");
    }
    let pin = exact(value, &keys)?;
    // Fee policy is interpreted by the app and Core, but must remain inside the
    // authenticated offline selection rather than borrowing the retail program.
    object(field(pin, "feeSponsor")?)?;
    let digest = sha(text(pin, "currentRuntimeSha256")?)?;
    if text(pin, "schema")? != "boi.current-wallet-runtime-pin.v1" {
        return Err(invalid());
    }
    let retained = field(pin, "financialOriginals")?;
    if let Some(companion) = companion {
        let profile = exact(
            companion,
            &[
                "generation",
                "schemeId",
                "currentRuntimeSha256",
                "financialOriginals",
            ],
        )?;
        let runtime_digest = sha(text(profile, "currentRuntimeSha256")?)?;
        if runtime_digest == digest {
            return Err(invalid());
        }
        let name = text(profile, "generation")?.as_bytes();
        if name.is_empty()
            || name.len() > 64
            || !(name[0].is_ascii_lowercase() || name[0].is_ascii_digit())
            || !name
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-".contains(c))
        {
            return Err(invalid());
        }
        let scheme = sha(text(profile, "schemeId")?)?;
        let alternate = field(profile, "financialOriginals")?;
        let new = object(alternate)?;
        let old = object(retained)?;
        if text(new, "schema")? != "iroha.kagemusha.spartan.wallet-financial-originals.v1"
            || text(old, "schema")? != "iroha.kagemusha.wallet-financial-originals.v1"
            || field(new, "verifierPack")? == field(old, "verifierPack")?
            || field(new, "producerInventory")? == field(old, "producerInventory")?
        {
            return Err(invalid());
        }
        // Never fall back across profiles after a partial match. The remaining pins,
        // including the inventory and carrier root, are checked by that profile alone.
        if blob(field(new, "verifierPack")?, VERIFIER_PACK_MAX_BYTES_V1)?
            == BlobV1::of(input.verifier_pack)
        {
            if input.originals_root.is_empty()
                || BlobV1::of(input.wallet_runtime).sha256 != runtime_digest
            {
                return Err(invalid());
            }
            return Ok(WalletRelease {
                digest: runtime_digest,
                financial: None,
                spartan: Some((scheme, spartan_profile(alternate, input)?)),
                previous_enrollment_releases: Vec::new(),
            });
        }
    }
    if BlobV1::of(input.wallet_runtime).sha256 != digest {
        return Err(invalid());
    }
    Ok(WalletRelease {
        digest,
        financial: financial(retained, input)?,
        spartan: None,
        previous_enrollment_releases: previous,
    })
}

/// BOI retains base enrollment and its policy. Only a matching independent signed
/// carrier may select the companion generation and its own policy/certificates.
pub(super) fn spartan_generation<'a>(
    runtime: &'a Map,
    scheme: [u8; 32],
    profile: &mut SpartanSelection,
) -> Result<&'a Map> {
    let generation = exact(
        field(runtime, "spartan_generation")?,
        &[
            "scheme_id",
            "scheme_original_base64",
            "enrollment_certificate_original_base64",
            "artifact_signer_certificate_original_base64",
            "manifest_digest",
            "installation_sha256",
            "eligibility_template_hex",
            "android",
            "apple",
        ],
    )?;
    if sha(text(generation, "scheme_id")?)? != scheme
        || sha(text(runtime, "scheme_id")?)? == scheme
        || sha(text(generation, "manifest_digest")?)? != profile.manifest_digest
    {
        return Err(invalid());
    }
    profile.installation_sha256 = Some(sha(text(generation, "installation_sha256")?)?);
    Ok(generation)
}

pub(super) fn runtime_tools(runtime: &Map) -> Result<()> {
    // These exact public paths are signed Core configuration DATA. Native neither
    // executes them nor treats them as a verifier or producer capability.
    for name in ["python_path", "openssl_path"] {
        let path = text(runtime, name)?;
        if !path.starts_with('/')
            || path.contains('\0')
            || path[1..]
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(invalid());
        }
    }
    for name in ["python_sha256", "openssl_sha256"] {
        sha(text(runtime, name)?)?;
    }
    Ok(())
}

pub(super) fn checkpoint(consensus: &Map) -> Result<()> {
    if [
        "checkpointSha256",
        "checkpointHeight",
        "checkpointContextId",
    ]
    .iter()
    .all(|name| consensus.get(*name) == Some(&Value::Null))
    {
        return Ok(());
    }
    sha(text(consensus, "checkpointSha256")?)?;
    let context = sha(text(consensus, "checkpointContextId")?)?;
    if !field(consensus, "checkpointHeight")?
        .as_u64()
        .is_some_and(|h| (2..=9_007_199_254_740_991).contains(&h))
        || context[31] & 1 != 1
        || (context[..31] == [0; 31] && context[31] == 1)
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod dual_selection_tests {
    use super::*;

    fn identity(data: &[u8]) -> Value {
        norito::json!({"bytes": (data.len()), "sha256": (hex::encode(BlobV1::of(data).sha256))})
    }

    #[test]
    fn boi_previous_enrollment_hashes_are_canonical_bounded_and_distinct_from_current() {
        let current = [0x77; 32];
        assert!(
            previous_enrollment_releases(None, current)
                .unwrap()
                .is_empty()
        );
        let strings = |items: &[&str]| {
            Value::Array(
                items
                    .iter()
                    .map(|item| Value::String(item.repeat(32)))
                    .collect(),
            )
        };
        for value in [
            Value::Null,
            strings(&[]),
            strings(&["00"]),
            strings(&["AB"]),
            strings(&["77"]),
            strings(&["12", "12"]),
            strings(&["32", "12"]),
            strings(&["1"]),
            strings(&["01", "02", "03", "04", "05", "06", "07", "08", "09"]),
        ] {
            assert!(previous_enrollment_releases(Some(&value), current).is_err());
        }
        let eight = strings(&["01", "02", "03", "04", "05", "06", "07", "08"]);
        assert_eq!(
            previous_enrollment_releases(Some(&eight), current)
                .unwrap()
                .len(),
            8
        );
    }

    #[test]
    fn boi_retained_and_spartan_require_their_own_complete_signed_inputs() {
        let alternate = norito::json!({"schema":"iroha.kagemusha.spartan.wallet-financial-originals.v1","producerCatalogDigest":("22".repeat(32)),"assetDigest":("33".repeat(32)),"manifestDigest":("44".repeat(32)),"verifierPack":(identity(b"new pack")),"producerInventory":(identity(b"new inventory")),"transport":(identity(b"new transport"))});
        let app = dual_release(alternate);
        let offered = |pack, inventory, runtime| RuntimeOriginals {
            app_manifest: b"application",
            envelope: b"envelope",
            wallet_runtime: runtime,
            verifier_pack: pack,
            producer_inventory: inventory,
            signed_genesis: b"genesis",
            originals_root: b"/test/carrier",
            registration_source: b"",
        };
        let app = object(&app).unwrap();
        let model =
            require_runtime(app, &offered(b"old pack", b"old inventory", b"old runtime")).unwrap();
        assert!(model.financial.is_some() && model.spartan.is_none());
        assert_eq!(model.previous_enrollment_releases, [[0x12; 32], [0x34; 32]]);
        let companion =
            require_runtime(app, &offered(b"new pack", b"new inventory", b"new runtime")).unwrap();
        assert!(companion.financial.is_none());
        assert_eq!(companion.spartan.unwrap().0, [0x55; 32]);
        assert!(companion.previous_enrollment_releases.is_empty());
        for (pack, inventory, runtime) in [
            (
                b"new pack".as_slice(),
                b"old inventory".as_slice(),
                b"new runtime".as_slice(),
            ),
            (b"old pack", b"new inventory", b"old runtime"),
            (b"old pack", b"old inventory", b"new runtime"),
            (b"new pack", b"new inventory", b"old runtime"),
        ] {
            assert!(require_runtime(app, &offered(pack, inventory, runtime)).is_err());
        }
    }

    fn dual_release(alternate: Value) -> Value {
        let legacy = norito::json!({"schema":"iroha.kagemusha.wallet-financial-originals.v1","producerCatalogDigest":("11".repeat(32)),"verifierPack":(identity(b"old pack")),"producerInventory":(identity(b"old inventory")),"transport":(identity(b"old transport"))});
        norito::json!({"walletRuntime":{"schema":"boi.current-wallet-runtime-pin.v1","previousEnrollmentReleases":[("12".repeat(32)),("34".repeat(32))],"currentRuntimeSha256":(hex::encode(BlobV1::of(b"old runtime").sha256)),"feeSponsor":{},"financialOriginals":(legacy),"spartan":{"generation":"boi-test-alternate","schemeId":("55".repeat(32)),"currentRuntimeSha256":(hex::encode(BlobV1::of(b"new runtime").sha256)),"financialOriginals":(alternate)}}})
    }

    fn companion(value: &Value, input: &RuntimeOriginals<'_>) -> Result<WalletRelease> {
        let app = dual_release(value.clone());
        require_runtime(object(&app)?, input)
    }

    // These signed-record grammar checks use public fixture data only.
    const FINANCIAL_SCHEMA: &str = "iroha.kagemusha.wallet-financial-originals.v1";
    const SPARTAN_SCHEMA: &str = "iroha.kagemusha.spartan.wallet-financial-originals.v1";
    const PACK: &[u8] = b"PUBLIC_SOFTWARE_DATA_UNADMITTED_SPARTAN_PACK";
    const INVENTORY: &[u8] = b"PUBLIC_SOFTWARE_DATA_UNADMITTED_SPARTAN_INVENTORY";
    const TRANSPORT: &[u8] = b"PUBLIC_SOFTWARE_DATA_UNADMITTED_SPARTAN_TRANSPORT";
    const ROOT: &[u8] = b"/PUBLIC_SOFTWARE_DATA_UNADMITTED_CARRIER";
    const MEMBERS: [&str; 7] = [
        "schema",
        "verifierPack",
        "producerInventory",
        "transport",
        "producerCatalogDigest",
        "assetDigest",
        "manifestDigest",
    ];

    fn offered<'a>(pack: &'a [u8], inventory: &'a [u8], root: &'a [u8]) -> RuntimeOriginals<'a> {
        RuntimeOriginals {
            app_manifest: b"app",
            envelope: b"envelope",
            wallet_runtime: b"new runtime",
            verifier_pack: pack,
            producer_inventory: inventory,
            signed_genesis: b"genesis",
            originals_root: root,
            registration_source: b"",
        }
    }
    fn record(schema: &str) -> Value {
        norito::json!({"schema":(schema),
            "verifierPack":(identity(PACK)),"producerInventory":(identity(INVENTORY)),
            "transport":(identity(TRANSPORT)),"producerCatalogDigest":(hex::encode([0x13; 32])),
            "assetDigest":(hex::encode([0x21; 32])),"manifestDigest":(hex::encode([0x34; 32]))})
    }
    fn changed(mut value: Value, key: &str, replacement: Option<Value>) -> Value {
        let Value::Object(map) = &mut value else {
            panic!("fixture object")
        };
        if let Some(replacement) = replacement {
            map.insert(key.into(), replacement);
        } else {
            map.remove(key);
        }
        value
    }
    fn retained_record() -> Value {
        let mut value = record(FINANCIAL_SCHEMA);
        for member in ["assetDigest", "manifestDigest"] {
            value = changed(value, member, None);
        }
        value
    }

    #[test]
    fn explicit_spartan_schema_selects_only_the_spartan_profile_pins() {
        let input = offered(PACK, INVENTORY, ROOT);
        let selected = companion(&record(SPARTAN_SCHEMA), &input).unwrap();
        assert!(selected.financial.is_none());
        let (_, profile) = selected.spartan.unwrap();
        assert_eq!(profile.release.pack, BlobV1::of(PACK));
        assert_eq!(profile.release.inventory, BlobV1::of(INVENTORY));
        assert_eq!(profile.release.transport, BlobV1::of(TRANSPORT));
        assert_eq!(profile.release.catalog_digest, [0x13; 32]);
        assert_eq!(profile.asset, [0x21; 32]);
        assert_eq!(profile.manifest_digest, [0x34; 32]);
        // The retained graph record keeps its exact members and never yields a profile.
        let graph = financial(&retained_record(), &input).unwrap();
        assert_eq!(graph.unwrap().pack_identity, BlobV1::of(PACK));
    }

    #[test]
    fn profiles_are_closed_and_selected_by_schema_never_by_shape() {
        let input = offered(PACK, INVENTORY, ROOT);
        // Spartan members under the retained schema, and the reverse, are refused.
        assert!(financial(&record(FINANCIAL_SCHEMA), &input).is_err());
        let reversed = changed(
            retained_record(),
            "schema",
            Some(Value::String(SPARTAN_SCHEMA.into())),
        );
        assert!(companion(&reversed, &input).is_err());
        for schema in [
            "iroha.kagemusha.spartan.wallet-financial-originals.v2",
            "iroha.kagemusha.wallet-financial-originals",
            "",
        ] {
            assert!(companion(&record(schema), &input).is_err(), "{schema}");
        }
        for member in MEMBERS {
            let missing = changed(record(SPARTAN_SCHEMA), member, None);
            assert!(companion(&missing, &input).is_err(), "{member}");
        }
        for (member, value) in [
            ("authority", Value::Bool(true)),
            ("programs", Value::String("00".into())),
            ("schema", Value::Null),
        ] {
            let candidate = changed(record(SPARTAN_SCHEMA), member, Some(value));
            assert!(companion(&candidate, &input).is_err(), "{member}");
        }
    }

    #[test]
    fn spartan_pins_are_bounded_nonzero_and_canonical() {
        let input = offered(PACK, INVENTORY, ROOT);
        for (pin, bound) in [
            ("verifierPack", MAX_PACK_BYTES),
            ("producerInventory", MAX_INVENTORY_BYTES),
            ("transport", MAX_JSON_BYTES),
        ] {
            for (member, value) in [
                ("bytes", Value::from(0u64)),
                ("bytes", Value::from(bound as u64 + 1)),
                ("sha256", Value::String("0".repeat(64))),
                ("sha256", Value::String("A".repeat(64))),
                ("stored", Value::from(1u64)),
            ] {
                let pinned = changed(record(SPARTAN_SCHEMA)[pin].clone(), member, Some(value));
                let candidate = changed(record(SPARTAN_SCHEMA), pin, Some(pinned));
                assert!(companion(&candidate, &input).is_err(), "{pin}.{member}");
            }
        }
        for pin in ["producerCatalogDigest", "assetDigest", "manifestDigest"] {
            for value in [
                Value::String("0".repeat(64)),
                Value::String("A".repeat(64)),
                Value::String("ab".repeat(31)),
                Value::Null,
            ] {
                let candidate = changed(record(SPARTAN_SCHEMA), pin, Some(value));
                assert!(companion(&candidate, &input).is_err(), "{pin}");
            }
        }
    }

    #[test]
    fn signed_spartan_blobs_use_the_carrier_readers_per_role_bounds() {
        for (role, maximum) in [
            ("verifierPack", MAX_PACK_BYTES),
            ("producerInventory", MAX_INVENTORY_BYTES),
            ("transport", MAX_JSON_BYTES),
        ] {
            for (size, accepted) in [(maximum, true), (maximum + 1, false)] {
                let bytes = vec![0x42; size];
                let selected = changed(record(SPARTAN_SCHEMA), role, Some(identity(&bytes)));
                let pack = if role == "verifierPack" { &bytes } else { PACK };
                let inventory = if role == "producerInventory" {
                    &bytes[..]
                } else {
                    INVENTORY
                };
                let input = offered(pack, inventory, ROOT);
                assert_eq!(
                    spartan_profile(&selected, &input).is_ok(),
                    accepted,
                    "{role} at {size} bytes"
                );
            }
        }
        let inventory = vec![0x42; MAX_JSON_BYTES + 1];
        let selected = changed(
            record(SPARTAN_SCHEMA),
            "producerInventory",
            Some(identity(&inventory)),
        );
        assert!(spartan_profile(&selected, &offered(PACK, &inventory, ROOT)).is_ok());
    }

    #[test]
    fn spartan_profile_binds_the_complete_offered_metadata_and_refuses_downgrade() {
        let selected = record(SPARTAN_SCHEMA);
        for (pack, inventory, root) in [
            (&b"other pack"[..], INVENTORY, ROOT),
            (PACK, &b"other inventory"[..], ROOT),
            (INVENTORY, PACK, ROOT),
            (&b""[..], INVENTORY, ROOT),
            (PACK, &b""[..], ROOT),
            (PACK, INVENTORY, &b""[..]),
            (&b""[..], &b""[..], &b""[..]),
        ] {
            assert!(companion(&selected, &offered(pack, inventory, root)).is_err());
        }
        // Signed absence is complete absence; it never becomes either profile.
        assert!(
            financial(&Value::Null, &offered(b"", b"", b""))
                .unwrap()
                .is_none()
        );
        assert!(financial(&Value::Null, &offered(PACK, INVENTORY, ROOT)).is_err());
    }
}
