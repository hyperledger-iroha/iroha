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

fn translate(mut old: HistoricalPayload, addresses: &Addresses) -> Checked<String> {
    for entry in old.entrypoints.iter_mut().flatten() {
        for trigger in &mut entry.triggers {
            if let Some(authority) = &mut trigger.authority {
                *authority = addresses.get(authority).ok_or(916u32)?.clone();
            }
            let raw = json::to_json(&trigger.filter).map_err(|_| 916u32)?;
            let filter = filters::manifest(&raw, addresses)?;
            trigger.filter =
                json::from_str(&json::to_json(&filter).map_err(|_| 916u32)?).map_err(|_| 916u32)?;
        }
    }
    json::to_json_bounded(&old, super::LIMIT).map_err(|_| 916)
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

// Both the strict importer and the non-executing storage review start here.
// There is no way to supply a replacement signing frame to this reader.
fn original_row(
    raw: &str,
    key: ContractArtifactId,
) -> Checked<(HistoricalPayload, String, Vec<u8>, ManifestProvenance)> {
    let spans = fields(raw, 0..raw.len())?;
    let span = member(&spans, "provenance")?;
    let original: ManifestProvenance = canonical(&raw[span.clone()], 911)?;
    if &raw[span.end..] != "}" {
        return Err(911);
    }
    let prefix = raw[..span.start]
        .strip_suffix(",\"provenance\":")
        .ok_or(911u32)?;
    let body = format!("{prefix}}}");
    // Every row belongs to the authenticated donor, including rows with no
    // account references. Verify its exact signing frame before any rekey.
    let old: HistoricalPayload = canonical(&body, 915)?;
    if old.code_hash != Some(key.code_hash) || old.abi_hash.is_none() {
        return Err(913);
    }
    let bytes = norito::encode_canonical(&old).map_err(|_| 917u32)?;
    original
        .signature
        .verify(&original.signer, &bytes)
        .map_err(|_| 918u32)?;
    Ok((old, body, bytes, original))
}

/// Derive a *non-executable* metadata view for the cold decoder. The caller
/// must retain the exact signed source separately. Never attach a historical
/// signature to a different payload or allow this path to request a signature.
pub(super) fn inspect_metadata(
    raw: &str,
    key: ContractArtifactId,
    abi: Hash,
    addresses: &Addresses,
) -> Checked<(String, bool, Vec<u8>, iroha_crypto::PublicKey)> {
    let (old, body, bytes, original) = original_row(raw, key)?;
    if old.abi_hash != Some(abi) {
        return Err(1274);
    }
    let callbacks = old
        .entrypoints
        .iter()
        .flatten()
        .map(|e| e.triggers.len())
        .sum::<usize>();
    let mut projected = translate(old, addresses)?;
    if body == projected {
        let manifest: ContractManifest = canonical(raw, 1275)?;
        if callbacks != 0
            || norito::encode_canonical(&manifest.signature_payload()).map_err(|_| 1275u32)?
                != bytes
        {
            return Err(1275);
        }
        return Ok((raw.to_owned(), false, bytes, original.signer));
    }
    if callbacks != 1 || projected.pop() != Some('}') {
        return Err(1276);
    }
    projected.push_str(",\"provenance\":null}");
    let manifest: ContractManifest = canonical(&projected, 1276)?;
    if manifest.provenance.is_some()
        || manifest.code_hash != Some(key.code_hash)
        || manifest.abi_hash != Some(abi)
        || norito::encode_canonical(&manifest.signature_payload()).map_err(|_| 1276u32)? == bytes
    {
        return Err(1276);
    }
    Ok((projected, true, bytes, original.signer))
}

fn verify(
    raw: &str,
    key: ContractArtifactId,
    addresses: &Addresses,
    review: &Review,
    used: &mut BTreeSet<String>,
    pending: &mut BTreeMap<String, Request>,
    incompatible_host: &mut bool,
) -> Checked<String> {
    let (old, body, bytes, original) = original_row(raw, key)?;
    if old.abi_hash != Some(Hash::prehashed(iroha_adoption_import::TAIRA_DRAFT_HOST_ABI)) {
        // Continue checking the other originals, including their undo images.
        // Never request an author signature over an unusable callback.
        *incompatible_host = true;
        return Ok(raw.to_owned());
    }
    let projected = translate(old, addresses)?;
    if projected == body {
        // Unchanged text can keep its signature only if the native signing
        // frame also agrees byte for byte.
        let manifest: ContractManifest = canonical(raw, 912)?;
        if norito::encode_canonical(&manifest.signature_payload()).map_err(|_| 914u32)? != bytes {
            return Err(912);
        }
        return Ok(raw.to_owned());
    }
    let payload = canonical(&projected, 916)?;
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
    let mut incompatible_host = false;
    let out = storage(raw, |_, key: ContractArtifactId, row| {
        let projected = row
            .map(|value| {
                verify(
                    value,
                    key,
                    addresses,
                    review,
                    &mut used,
                    &mut pending,
                    &mut incompatible_host,
                )
            })
            .transpose()?;
        Ok((key, projected))
    })?;
    if incompatible_host {
        return Err(1198);
    }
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
            abi_hash: Some(Hash::prehashed(iroha_adoption_import::TAIRA_DRAFT_HOST_ABI)),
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
    fn only_a_verified_change_to_the_trigger_needs_author_review() {
        use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
        use iroha_data_model::{
            account::{AccountId, address::ChainDiscriminantGuard},
            events::{
                EventFilterBox,
                pipeline::{BlockEventFilter, PipelineEventFilterBox},
                time::{ExecutionTime, TimeEventFilter},
                trigger_completed::TriggerCompletedEventFilter,
            },
            smart_contract::manifest::{EntrypointDescriptor, TriggerDescriptor},
        };
        use iroha_model_base::topology::DataSpaceId;
        use norito::json::JsonKeyCodec as _;

        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let mut payload = signing_body();
        let mut key = String::new();
        ContractArtifactId::new(DataSpaceId::new(8), payload.code_hash.unwrap())
            .encode_json_key(&mut key);
        let triggers = [
            EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::PreCommit)),
            EventFilterBox::Pipeline(PipelineEventFilterBox::Block(BlockEventFilter::default())),
            EventFilterBox::TriggerCompleted(TriggerCompletedEventFilter::new()),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, filter)| TriggerDescriptor {
            id: format!("wake{i}").parse().unwrap(),
            repeats: Repeats::Exactly(1),
            filter,
            authority: None,
            metadata: Metadata::default(),
            callback: TriggerCallback {
                namespace: None,
                entrypoint: "run".into(),
            },
        })
        .collect();
        payload.entrypoints = Some(vec![EntrypointDescriptor {
            name: "run".into(),
            kind: EntryPointKind::Kotoage,
            params: vec![],
            argument_schema: None,
            return_type: None,
            return_schema: None,
            authorization: EntrypointAuthorizationV1::Anyone,
            read_keys: vec![],
            write_keys: vec![],
            access_hints_complete: None,
            access_hints_skipped: vec![],
            triggers,
        }]);
        let row = |mut body: String, proof: &ManifestProvenance| {
            assert_eq!(body.pop(), Some('}'));
            format!(r#"{body},"provenance":{}}}"#, json::to_json(proof).unwrap())
        };
        let store = |row: &str| format!(r#"{{"revert":{{}},"blocks":{{{key}:{row}}}}}"#);
        let mut review = Review::default();
        let original = signed(1, &norito::encode_canonical(&payload).unwrap());
        let body = json::to_json(&payload).unwrap();
        let mut old: HistoricalPayload = canonical(&body, 915).unwrap();
        let unchanged = store(&row(body, &original));
        let mut retired = payload.clone();
        retired.abi_hash = Some(Hash::new(b"retired host"));
        let proof = signed(1, &norito::encode_canonical(&retired).unwrap());
        let incompatible = store(&row(json::to_json(&retired).unwrap(), &proof));
        assert_eq!(
            convert(&incompatible, &Addresses::new(), &mut review),
            Err(1198)
        );
        assert!(review.requests().is_err());
        let tampered = store(&row(json::to_json(&retired).unwrap(), &original));
        assert_eq!(convert(&tampered, &Addresses::new(), &mut review), Err(918));
        assert_eq!(
            convert(&unchanged, &Addresses::new(), &mut review),
            Ok(unchanged)
        );

        let pair = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
        let controller = AccountController::Single(pair.public_key().clone());
        let prior = retired_literal(
            &predecessor_id_bytes(&controller).unwrap(),
            TAIRA_DISCRIMINANT,
        )
        .unwrap();
        let account = AccountId::new(pair.public_key().clone());
        let addresses = Addresses::from([(prior.clone(), account.to_string())]);
        old.entrypoints.as_mut().unwrap()[0].triggers[0].authority = Some(prior);
        let body = json::to_json(&old).unwrap();
        assert_eq!(
            convert(
                &store(&row(body.clone(), &original)),
                &addresses,
                &mut review
            ),
            Err(918)
        );
        assert!(review.requests().is_err());

        let source = row(body, &signed(1, &norito::encode_canonical(&old).unwrap()));
        let artifact = ContractArtifactId::new(DataSpaceId::new(8), payload.code_hash.unwrap());
        let mut one: HistoricalPayload = canonical(&json::to_json(&old).unwrap(), 915).unwrap();
        one.entrypoints.as_mut().unwrap()[0].triggers.truncate(1);
        let single = row(
            json::to_json(&one).unwrap(),
            &signed(1, &norito::encode_canonical(&one).unwrap()),
        );
        let abi = payload.abi_hash.unwrap();
        assert_eq!(
            inspect_metadata(&single, artifact, abi, &Addresses::new()),
            Err(916)
        );
        let (metadata, detached, frame, signer) =
            inspect_metadata(&single, artifact, abi, &addresses).unwrap();
        assert!(detached);
        assert_eq!(frame, original_row(&single, artifact).unwrap().2);
        assert_eq!(signer, original.signer);
        let typed: ContractManifest = canonical(&metadata, 912).unwrap();
        assert!(typed.provenance.is_none());
        assert_eq!(
            typed.entrypoints.unwrap()[0].triggers[0].authority.as_ref(),
            Some(&account)
        );
        assert!(convert(&store(&metadata), &addresses, &mut Review::default()).is_err());
        assert_eq!(
            inspect_metadata(&source, artifact, abi, &addresses),
            Err(1276)
        );
        let id = hex::encode(hash(source.as_bytes()));
        let input = store(&source);
        assert_eq!(convert(&input, &addresses, &mut review), Err(919));
        payload.entrypoints.as_mut().unwrap()[0].triggers[0].authority = Some(account);
        assert_eq!(review.pending[&id].payload, payload);
        let approval = signed(1, &norito::encode_canonical(&payload).unwrap());
        let expected = store(&row(json::to_json(&payload).unwrap(), &approval));
        let approvals = json::to_json(&BTreeMap::from([(id, approval)])).unwrap();
        let mut review = Review::from_approvals(&approvals).unwrap();
        assert_eq!(convert(&input, &addresses, &mut review), Ok(expected));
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
