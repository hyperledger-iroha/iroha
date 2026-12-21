//! Verify the predecessor's own signing payload. The signature covers all
//! trigger declarations, including callback filters and authority overrides.
//! An old signature is never attached to a different native signing body.
use super::super::{TAIRA_DISCRIMINANT, triggers::filters};
use super::{Addresses, Checked, canonical, fields, member, storage};
use iroha_adoption_import::{decode_retired_literal, retired_controller};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountController,
    smart_contract::{
        ContractArtifactId,
        entrypoint::{EntrypointArgumentSchemaV1, EntrypointValueTypeV1},
        manifest::{
            AccessSetHints, ContractEnumTypeDescriptorV1, ContractErrorMessage,
            ContractErrorTypeDescriptor, ContractEventDescriptorV1, ContractManifest,
            ContractManifestSignaturePayload, ContractPermissionDescriptorV1, EntryPointKind,
            EntrypointAuthorizationV1, EntrypointParamDescriptor, KotobaTranslationEntry,
            ManifestProvenance, StateDescriptor, TriggerCallback,
        },
    },
    trigger::{TriggerId, action::Repeats},
};
use iroha_model_base::metadata::Metadata;
use norito::{
    codec::Encode,
    derive::{JsonDeserialize, JsonSerialize},
    json,
};

#[derive(Encode, JsonSerialize, JsonDeserialize, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::smart_contract::manifest::ContractManifestSignaturePayload"
)]
struct HistoricalPayload {
    seiyaku_name: Option<String>,
    code_hash: Option<Hash>,
    abi_hash: Option<Hash>,
    compiler_fingerprint: Option<String>,
    features_bitmap: Option<u64>,
    access_set_hints: Option<AccessSetHints>,
    permissions: Vec<ContractPermissionDescriptorV1>,
    events: Vec<ContractEventDescriptorV1>,
    entrypoints: Option<Vec<Entry>>,
    states: Option<Vec<StateDescriptor>>,
    error_types: Option<Vec<ContractErrorTypeDescriptor>>,
    enum_types: Vec<ContractEnumTypeDescriptorV1>,
    error_messages: Option<Vec<ContractErrorMessage>>,
    kotoba: Option<Vec<KotobaTranslationEntry>>,
}

#[derive(Encode, JsonDeserialize, JsonSerialize)]
struct Entry {
    name: String,
    kind: EntryPointKind,
    params: Vec<EntrypointParamDescriptor>,
    argument_schema: Option<EntrypointArgumentSchemaV1>,
    return_type: Option<String>,
    return_schema: Option<EntrypointValueTypeV1>,
    authorization: EntrypointAuthorizationV1,
    read_keys: Vec<String>,
    write_keys: Vec<String>,
    access_hints_complete: Option<bool>,
    access_hints_skipped: Vec<String>,
    triggers: Vec<Trigger>,
}

#[derive(JsonSerialize, JsonDeserialize)]
struct Trigger {
    id: TriggerId,
    repeats: Repeats,
    filter: String,
    authority: Option<String>,
    metadata: Metadata,
    callback: TriggerCallback,
}
#[derive(Encode)]
struct WireTrigger {
    id: TriggerId,
    repeats: Repeats,
    filter: filters::RetiredBox,
    authority: Option<AccountController>,
    metadata: Metadata,
    callback: TriggerCallback,
}
impl norito::SerializePayload for Trigger {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        let filter =
            json::to_json(&self.filter).map_err(|_| norito::Error::NonCanonicalEncoding)?;
        let wire = WireTrigger {
            id: self.id.clone(),
            repeats: self.repeats.clone(),
            filter: filters::historical(&filter)
                .map_err(|_| norito::Error::NonCanonicalEncoding)?,
            authority: self
                .authority
                .as_deref()
                .map(|id| {
                    let retired = decode_retired_literal(id, TAIRA_DISCRIMINANT)?;
                    retired_controller(&retired)
                })
                .transpose()
                .map_err(|_| norito::Error::NonCanonicalEncoding)?,
            metadata: self.metadata.clone(),
            callback: self.callback.clone(),
        };
        norito::SerializePayload::serialize(&wire, w)
    }
}

// A changed callback is a new signing body. Only the original author can
// approve it. The importer never exports a private key or signs on their
// behalf. Each request is addressed by the hash of the full original row.
use super::super::hash;
use std::collections::{BTreeMap, BTreeSet};

#[derive(JsonSerialize)]
struct Request {
    original_signer: iroha_crypto::PublicKey,
    payload_hex: String,
    payload: ContractManifestSignaturePayload,
}

#[derive(Default)]
pub(in super::super) struct Review {
    approvals: Option<BTreeMap<String, ManifestProvenance>>,
    pending: BTreeMap<String, Request>,
}

impl Review {
    pub(in super::super) fn from_approvals(raw: &str) -> Checked<Self> {
        let approvals: BTreeMap<String, ManifestProvenance> = canonical(raw, 927)?;
        if approvals.is_empty()
            || approvals.keys().any(|k| {
                k.len() != 64
                    || !k
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        {
            return Err(927);
        }
        Ok(Self {
            approvals: Some(approvals),
            ..Self::default()
        })
    }

    pub(in super::super) fn requests(&self) -> Checked<String> {
        if self.approvals.is_some() || self.pending.is_empty() {
            return Err(928);
        }
        json::to_json_bounded(&self.pending, super::LIMIT).map_err(|_| 928)
    }
}

fn translate(
    mut old: HistoricalPayload,
    addresses: &Addresses,
) -> Checked<ContractManifestSignaturePayload> {
    let mut has_trigger = false;
    for entry in old.entrypoints.iter_mut().flatten() {
        for trigger in &mut entry.triggers {
            has_trigger = true;
            if let Some(authority) = &mut trigger.authority {
                *authority = addresses.get(authority).ok_or(916u32)?.clone();
            }
            let raw = json::to_json(&trigger.filter).map_err(|_| 916u32)?;
            let filter = filters::manifest(&raw, addresses)?;
            trigger.filter =
                json::from_str(&json::to_json(&filter).map_err(|_| 916u32)?).map_err(|_| 916u32)?;
        }
    }
    if !has_trigger {
        return Err(915);
    }
    let raw = json::to_json_bounded(&old, super::LIMIT).map_err(|_| 916u32)?;
    canonical(&raw, 916)
}

fn authorize(
    original: &ManifestProvenance,
    payload: ContractManifestSignaturePayload,
    replacement: Option<&ManifestProvenance>,
) -> Checked<Result<String, Request>> {
    let bytes = norito::encode_canonical(&payload).map_err(|_| 914u32)?;
    let Some(approval) = replacement else {
        return Ok(Err(Request {
            original_signer: original.signer.clone(),
            payload_hex: hex::encode(bytes),
            payload,
        }));
    };
    if original.signer != approval.signer {
        return Err(929);
    }
    approval
        .signature
        .verify(&original.signer, &bytes)
        .map_err(|_| 929u32)?;
    let mut raw = json::to_json_bounded(&payload, super::LIMIT).map_err(|_| 929u32)?;
    if raw.pop() != Some('}') {
        return Err(929);
    }
    raw.push_str(",\"provenance\":");
    raw.push_str(&json::to_json(approval).map_err(|_| 929u32)?);
    raw.push('}');
    let _: ContractManifest = canonical(&raw, 929)?;
    Ok(Ok(raw))
}

fn verify(
    raw: &str,
    key: ContractArtifactId,
    addresses: &Addresses,
    review: &Review,
    used: &mut BTreeSet<String>,
    pending: &mut BTreeMap<String, Request>,
) -> Checked<String> {
    let spans = fields(raw, 0..raw.len())?;
    let span = member(&spans, "provenance")?;
    let provenance: Option<ManifestProvenance> = canonical(&raw[span.clone()], 911)?;
    if &raw[span.end..] != "}" {
        return Err(911);
    }
    let prefix = raw[..span.start]
        .strip_suffix(",\"provenance\":")
        .ok_or(911u32)?;
    let body = format!("{prefix}}}");
    if let Ok(current) = canonical::<ContractManifest>(raw, 912) {
        if current.code_hash != Some(key.code_hash) {
            return Err(913);
        }
        let payload: ContractManifestSignaturePayload = canonical(&body, 912)?;
        let bytes = norito::encode_canonical(&payload).map_err(|_| 914u32)?;
        if let Some(p) = provenance {
            p.signature.verify(&p.signer, &bytes).map_err(|_| 918u32)?;
        }
        return Ok(raw.to_owned());
    }
    let old: HistoricalPayload = canonical(&body, 915)?;
    if old.code_hash != Some(key.code_hash) {
        return Err(913);
    }
    let original = provenance.ok_or(916u32)?;
    let bytes = norito::encode_canonical(&old).map_err(|_| 917u32)?;
    original
        .signature
        .verify(&original.signer, &bytes)
        .map_err(|_| 918u32)?;
    let payload = translate(old, addresses)?;
    let id = hex::encode(hash(raw.as_bytes()));
    let replacement = review.approvals.as_ref().and_then(|rows| rows.get(&id));
    match authorize(&original, payload, replacement)? {
        Ok(approved) => {
            used.insert(id);
            Ok(approved)
        }
        Err(request) => {
            pending.insert(id, request);
            // Keep the unmodified predecessor for envelope verification.
            // The entire result will be refused at the end of the scan.
            Ok(raw.to_owned())
        }
    }
}

pub(super) fn convert(raw: &str, addresses: &Addresses, review: &mut Review) -> Checked<String> {
    review.pending.clear();
    let mut used = BTreeSet::new();
    let mut pending = BTreeMap::new();
    let out = storage(raw, |key: ContractArtifactId, row| {
        let projected = row
            .map(|value| verify(value, key, addresses, review, &mut used, &mut pending))
            .transpose()?;
        Ok((key, projected))
    })?;
    if review
        .approvals
        .as_ref()
        .is_some_and(|rows| used.len() != rows.len() || !pending.is_empty())
    {
        return Err(929);
    }
    if !pending.is_empty() {
        review.pending = pending;
        return Err(919);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    fn signing_body() -> ContractManifestSignaturePayload {
        ContractManifestSignaturePayload {
            seiyaku_name: None,
            code_hash: Some(Hash::new(b"code")),
            abi_hash: Some(Hash::new(b"abi")),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            permissions: vec![],
            events: vec![],
            entrypoints: None,
            states: None,
            error_types: None,
            enum_types: vec![],
            error_messages: None,
            kotoba: None,
        }
    }
    fn signed(seed: u8, body: &[u8]) -> ManifestProvenance {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        ManifestProvenance {
            signer: pair.public_key().clone(),
            signature: Signature::try_new(pair.private_key(), body).unwrap(),
        }
    }
    #[test]
    fn replacement_requires_the_original_author_and_exact_new_body() {
        let body = signing_body();
        let bytes = norito::encode_canonical(&body).unwrap();
        let original = signed(1, b"retired");
        let request = authorize(&original, body.clone(), None)
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(request.payload_hex, hex::encode(&bytes));
        assert_eq!(request.original_signer, original.signer);
        for bad in [&original, &signed(2, &bytes), &signed(1, b"altered")] {
            assert!(matches!(
                authorize(&original, body.clone(), Some(bad)),
                Err(929)
            ));
        }
        let approval = signed(1, &bytes);
        let json = authorize(&original, body.clone(), Some(&approval))
            .unwrap()
            .ok()
            .unwrap();
        let approved: ContractManifest = canonical(&json, 929).unwrap();
        assert_eq!(approved.provenance, Some(approval));
    }
    #[test]
    fn no_extra_or_unbound_approvals_can_be_supplied() {
        assert!(Review::from_approvals("{}").is_err());
        assert!(Review::default().requests().is_err());
        let approval = signed(3, b"payload");
        let approvals = BTreeMap::from([("a".repeat(64), approval)]);
        let json = json::to_json(&approvals).unwrap();
        assert!(Review::from_approvals(&json.replace(&"a".repeat(64), "x")).is_err());
        let mut review = Review::from_approvals(&json).unwrap();
        assert_eq!(
            convert(
                r#"{"revert":{},"blocks":{}}"#,
                &Addresses::new(),
                &mut review
            ),
            Err(929)
        );
    }
}
