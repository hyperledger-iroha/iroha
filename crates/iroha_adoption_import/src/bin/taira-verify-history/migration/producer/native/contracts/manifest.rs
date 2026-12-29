//! Verify the predecessor's own signing payload. The signature covers all
//! trigger declarations, including callback filters and authority overrides.
//! An old signature is never attached to a different native signing body.
//!
//! The old release stores a manifest without a look at the accounts in it. Any account can store
//! a program whose triggers name an account that nobody registered. So no such name refuses here.
//! A declaration gives nobody a right: only an activation registers its trigger, with checks of
//! its own.
use super::super::{TAIRA_DISCRIMINANT, identities::unlisted, triggers::filters};
use super::{Addresses, Checked, canonical, fields, member};
use iroha_adoption_import::{
    decode_retired_literal, predecessor::PredecessorAddressError as Cause, retired_controller,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountController, MultisigPolicyError},
    smart_contract::{
        ContractArtifactId,
        entrypoint::{EntrypointArgumentSchemaV1, EntrypointValueTypeV1},
        manifest::{
            AccessSetHints, ContractEnumTypeDescriptorV1, ContractErrorMessage,
            ContractErrorTypeDescriptor, ContractEventDescriptorV1, ContractManifest,
            ContractPermissionDescriptorV1, EntryPointKind, EntrypointAuthorizationV1,
            EntrypointParamDescriptor, KotobaTranslationEntry, ManifestProvenance, StateDescriptor,
            TriggerCallback,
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

/// Whether a declaration names an account with a policy that this release cannot hold.
///
/// The old release took policies of any encoded size. This one has a limit, so it can neither
/// read such an account nor derive an ID for it.
fn too_large(trigger: &Trigger) -> bool {
    let account = trigger.authority.as_deref().is_some_and(|old| {
        matches!(
            decode_retired_literal(old, TAIRA_DISCRIMINANT),
            Err(Cause::DecodeResourceLimit
                | Cause::InvalidMultisigPolicy(MultisigPolicyError::PolicyTooLarge { .. }))
        )
    });
    account || json::to_json(&trigger.filter).is_ok_and(|raw| filters::too_large(&raw))
}

fn declarations(manifest: &HistoricalPayload) -> usize {
    let entries = manifest.entrypoints.iter().flatten();
    entries.map(|entry| entry.triggers.len()).sum()
}

fn translate(mut old: HistoricalPayload, addresses: &Addresses) -> Checked<String> {
    for entry in old.entrypoints.iter_mut().flatten() {
        for trigger in &mut entry.triggers {
            if let Some(authority) = &mut trigger.authority {
                // A registered account keeps the ID of the account table. Every other one gets
                // its ID by the published rule alone. The old address holds the complete policy
                // of a multisig account, so the rule needs nobody who knows its members.
                *authority = match addresses.get(authority) {
                    Some(new) => new.clone(),
                    None => unlisted(authority).map_err(|_| 916u32)?.to_string(),
                };
            }
            let raw = json::to_json(&trigger.filter).map_err(|_| 916u32)?;
            let filter = filters::manifest(&raw, addresses)?;
            trigger.filter =
                json::from_str(&json::to_json(&filter).map_err(|_| 916u32)?).map_err(|_| 916u32)?;
        }
    }
    json::to_json_bounded(&old, super::LIMIT).map_err(|_| 916)
}

// There is no way to supply a replacement signing frame to this reader.
//
// It drops the declarations that name an account with a policy above the limit of this release.
// Then it returns no frame: this release cannot build the signed bytes again. The old node
// verified the signature before it stored the row.
fn original_row(
    raw: &str,
    key: ContractArtifactId,
) -> Checked<(
    HistoricalPayload,
    String,
    Option<Vec<u8>>,
    ManifestProvenance,
)> {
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
    let mut old: HistoricalPayload = canonical(&body, 915)?;
    if old.code_hash != Some(key.code_hash) || old.abi_hash.is_none() {
        return Err(913);
    }
    let declared = declarations(&old);
    for entry in old.entrypoints.iter_mut().flatten() {
        entry.triggers.retain(|trigger| !too_large(trigger));
    }
    if declarations(&old) != declared {
        return Ok((old, body, None, original));
    }
    let bytes = norito::encode_canonical(&old).map_err(|_| 917u32)?;
    original
        .signature
        .verify(&original.signer, &bytes)
        .map_err(|_| 918u32)?;
    Ok((old, body, Some(bytes), original))
}

/// Verify the author's signature over one source row and derive the row that the
/// current types can read.
///
/// A row without an account identifier keeps its exact text and signature. A trigger that
/// names an account needs the new form of its identifier. The old signature does not cover
/// that text, so the derived row carries none. The caller retains the exact signed source
/// separately. This path never requests a signature.
///
/// The result is the row, whether it lost its signature, the signed bytes and the author. The
/// signed bytes are empty if the derived row lacks a declaration of the source, because that
/// declaration names an account that this release cannot hold.
pub(super) fn inspect_metadata(
    raw: &str,
    key: ContractArtifactId,
    abi: Hash,
    addresses: &Addresses,
) -> Checked<(String, bool, Vec<u8>, iroha_crypto::PublicKey)> {
    let (old, body, frame, original) = original_row(raw, key)?;
    if old.abi_hash != Some(abi) {
        return Err(1274);
    }
    let callbacks = declarations(&old);
    let mut projected = translate(old, addresses)?;
    if body == projected {
        let bytes = frame.ok_or(1275u32)?;
        let manifest: ContractManifest = canonical(raw, 1275)?;
        if norito::encode_canonical(&manifest.signature_payload()).map_err(|_| 1275u32)? != bytes {
            return Err(1275);
        }
        return Ok((raw.to_owned(), false, bytes, original.signer));
    }
    // Only a trigger can name an account.
    if (frame.is_some() && callbacks == 0) || projected.pop() != Some('}') {
        return Err(1276);
    }
    projected.push_str(",\"provenance\":null}");
    let manifest: ContractManifest = canonical(&projected, 1276)?;
    let derived = norito::encode_canonical(&manifest.signature_payload()).map_err(|_| 1276u32)?;
    if manifest.provenance.is_some()
        || manifest.code_hash != Some(key.code_hash)
        || manifest.abi_hash != Some(abi)
        || frame.as_ref() == Some(&derived)
    {
        return Err(1276);
    }
    Ok((projected, true, frame.unwrap_or_default(), original.signer))
}

#[cfg(test)]
mod tests {
    use super::super::{carry, storage};
    use super::filters::tests::by_call;
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use iroha_adoption_import::{
        PredecessorDerivation,
        predecessor::{PREDECESSOR_MULTISIG_HEADER, predecessor_i105, predecessor_id_bytes},
    };
    use iroha_crypto::{Algorithm, KeyPair, PublicKey, Signature};
    use iroha_data_model::{
        account::{
            AccountId, MultisigMember, MultisigPolicy, address::ChainDiscriminantGuard,
            curve::CurveId, protocol_domains,
        },
        events::{EventFilterBox, execute_trigger::ExecuteTriggerEventFilter},
        smart_contract::{
            contract_code_hash,
            manifest::{ContractManifestSignaturePayload, TriggerDescriptor},
        },
    };
    use iroha_model_base::topology::DataSpaceId;
    use norito::json::JsonKeyCodec as _;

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
    fn row(mut body: String, proof: &ManifestProvenance) -> String {
        assert_eq!(body.pop(), Some('}'));
        format!(r#"{body},"provenance":{}}}"#, json::to_json(proof).unwrap())
    }
    #[test]
    fn a_signed_row_changes_only_where_a_trigger_names_an_account() {
        use iroha_adoption_import::retired_literal;
        use iroha_data_model::{
            events::{
                pipeline::{BlockEventFilter, PipelineEventFilterBox},
                time::{ExecutionTime, TimeEventFilter},
                trigger_completed::TriggerCompletedEventFilter,
            },
            smart_contract::manifest::EntrypointDescriptor,
        };

        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let mut payload = signing_body();
        let abi = payload.abi_hash.unwrap();
        let artifact = ContractArtifactId::new(DataSpaceId::new(8), payload.code_hash.unwrap());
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
        let read =
            |row: &str, addresses: &Addresses| inspect_metadata(row, artifact, abi, addresses);
        let none = Addresses::new();
        let original = signed(1, &norito::encode_canonical(&payload).unwrap());
        let body = json::to_json(&payload).unwrap();
        let mut old: HistoricalPayload = canonical(&body, 915).unwrap();
        // Several triggers without an account keep the exact text and its signature.
        let unchanged = row(body, &original);
        assert_eq!(
            read(&unchanged, &none),
            Ok((
                unchanged.clone(),
                false,
                norito::encode_canonical(&payload).unwrap(),
                original.signer.clone()
            ))
        );
        assert_eq!(
            inspect_metadata(&unchanged, artifact, Hash::new(b"other"), &none),
            Err(1274)
        );
        let foreign = ContractArtifactId::new(DataSpaceId::new(8), Hash::new(b"another program"));
        assert_eq!(inspect_metadata(&unchanged, foreign, abi, &none), Err(913));
        // The signature covers the stamp and every trigger.
        let mut altered = payload.clone();
        altered.entrypoints.as_mut().unwrap()[0].triggers.pop();
        let tampered = row(json::to_json(&altered).unwrap(), &original);
        assert_eq!(read(&tampered, &none), Err(918));
        let unsigned = json::to_json(&payload).unwrap();
        assert!(read(&unsigned, &none).is_err());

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
        assert_eq!(read(&row(body.clone(), &original), &addresses), Err(918));

        let source = row(body, &signed(1, &norito::encode_canonical(&old).unwrap()));
        // The same account without a row of its own gets the same ID.
        assert_eq!(read(&source, &none), read(&source, &addresses));
        // An account table that names another ID is followed.
        let other = Addresses::from([(addresses.keys().next().unwrap().clone(), id(8))]);
        assert_ne!(read(&source, &other), read(&source, &addresses));
        let (derived, detached, frame, signer) = read(&source, &addresses).unwrap();
        assert!(detached);
        assert_eq!(
            Some(&frame),
            original_row(&source, artifact).unwrap().2.as_ref()
        );
        assert_eq!(signer, original.signer);
        // Nothing but the identifier changed, and no signature covers the new text.
        payload.entrypoints.as_mut().unwrap()[0].triggers[0].authority = Some(account);
        let typed: ContractManifest = canonical(&derived, 912).unwrap();
        assert_eq!(
            norito::encode_canonical(&typed.signature_payload()).unwrap(),
            norito::encode_canonical(&payload).unwrap()
        );
        assert!(typed.provenance.is_none());
        // The derived row is no source: it cannot be read a second time.
        assert_eq!(read(&derived, &addresses), Err(911));
    }

    fn key(seed: u8) -> PublicKey {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        pair.public_key().clone()
    }
    fn id(seed: u8) -> String {
        AccountId::new(key(seed)).to_string()
    }
    /// The old address of an account with these keys. One of them is enough to sign for it.
    fn address(mut keys: Vec<PublicKey>) -> String {
        keys.sort_unstable();
        let id = if let [key] = &keys[..] {
            predecessor_id_bytes(&AccountController::Single(key.clone())).unwrap()
        } else {
            let mut id = vec![PREDECESSOR_MULTISIG_HEADER, 1, 1, 0, 1];
            id.extend(u16::try_from(keys.len()).unwrap().to_be_bytes());
            for key in &keys {
                let (algorithm, key) = key.to_bytes();
                id.extend([CurveId::from_algorithm(algorithm).as_u8(), 0, 1]);
                id.extend(u16::try_from(key.len()).unwrap().to_be_bytes());
                id.extend_from_slice(key);
            }
            id
        };
        predecessor_i105(&id, TAIRA_DISCRIMINANT)
    }
    fn declaration(name: &str, authority: Option<String>, filter: String) -> Trigger {
        Trigger {
            id: name.parse().unwrap(),
            repeats: Repeats::Exactly(1),
            filter,
            authority,
            metadata: Metadata::default(),
            callback: TriggerCallback {
                namespace: None,
                entrypoint: "run".into(),
            },
        }
    }
    /// A manifest of one entry point with these triggers.
    fn declaring(code: Hash, abi: Hash, triggers: Vec<Trigger>) -> HistoricalPayload {
        let mut payload = signing_body();
        payload.code_hash = Some(code);
        payload.abi_hash = Some(abi);
        let mut old: HistoricalPayload = canonical(&json::to_json(&payload).unwrap(), 915).unwrap();
        old.entrypoints = Some(vec![Entry {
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
        old
    }
    fn triggers(manifest: &ContractManifest) -> &[TriggerDescriptor] {
        &manifest.entrypoints.as_ref().unwrap()[0].triggers
    }

    /// Anybody can store such a manifest, because the old release looks for neither account.
    #[test]
    fn accounts_that_nobody_registered_get_their_id_by_the_rule_in_both_images() {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        // The smallest program that the carrier takes: an old stamp and an interface.
        let abi = "7531b45dd9d79aabc3a0f64ab30a053af847dfe248078cff839ab2e14e3261a7";
        let abi: [u8; 32] = hex::decode(abi).unwrap().try_into().unwrap();
        let mut code = vec![7; 160];
        code[..6].copy_from_slice(b"IVM\0\x01\x01");
        code[16] = 1;
        code[17..49].copy_from_slice(&abi);
        code[49..61].copy_from_slice(b"CNTR\x32\0\0\0NRT0");
        let program = ContractArtifactId::new(DataSpaceId::UNIVERSAL, contract_code_hash(&code));
        let mut place = String::new();
        program.encode_json_key(&mut place);
        let abi = Hash::prehashed(abi);

        let members = [22, 23].map(|seed| MultisigMember::new(key(seed), 1).unwrap());
        let policy = MultisigPolicy::new(1, members.to_vec()).unwrap();
        // This one belongs to the network. It has no key, so the rule for keys would be wrong.
        let domain = protocol_domains::PROFILE_KEYLESS_ROLE;
        let fields = [
            b"sora-nexus-v1".to_vec(),
            b"gov.slash_receiver_account".to_vec(),
        ];
        let retired = PredecessorDerivation::NonSigningKey(fields.to_vec()).retired_id(domain);
        let network = retired_controller(&retired).unwrap();
        for (keys, new) in [
            (vec![key(21)], AccountId::new(key(21))),
            (
                vec![key(22), key(23)],
                AccountController::Multisig(policy).account_id().unwrap(),
            ),
            (
                vec![network.single_signatory().unwrap().clone()],
                AccountId::protocol(domain, &[&fields[0], &fields[1]]),
            ),
        ] {
            let signed_row = |name: &str| {
                let trigger = declaration(name, Some(address(keys.clone())), by_call(keys.clone()));
                let old = declaring(program.code_hash, abi, vec![trigger]);
                let proof = signed(1, &norito::encode_canonical(&old).unwrap());
                row(json::to_json(&old).unwrap(), &proof)
            };
            let none = r#"{"revert":{},"blocks":{}}"#;
            let codes = json::to_json(&code).unwrap();
            let codes = format!(r#"{{"revert":{{}},"blocks":{{{place}:{codes}}}}}"#);
            let (before, now) = (signed_row("before"), signed_row("now"));
            let manifests = format!(
                r#"{{"revert":{{{place}:{{"value":{before}}}}},"blocks":{{{place}:{now}}}}}"#
            );
            let stores = [
                "data_triggers",
                "pipeline_triggers",
                "time_triggers",
                "by_call_triggers",
                "ids",
                "contracts",
            ];
            let stores = stores.map(|name| format!(r#""{name}":{none}"#));
            let source = carry::Tables {
                codes: &codes,
                manifests: &manifests,
                instances: none,
                bindings: none,
                triggers: &format!("{{{}}}", stores.join(",")),
            };
            let outcomes = carry::retain_all(&codes, &manifests, none, none).unwrap();
            let carried = carry::carry(source, &Addresses::new(), &outcomes).unwrap();
            // A row that its author did not sign still refuses, in both images.
            for name in ["before", "now"] {
                let manifests =
                    manifests.replacen(&format!(r#""id":"{name}""#), r#""id":"other""#, 1);
                let source = carry::Tables {
                    manifests: &manifests,
                    ..source
                };
                assert_eq!(
                    carry::carry(source, &Addresses::new(), &outcomes).err(),
                    Some(carry::Refusal {
                        code: 918,
                        program: Some(program),
                        trigger: None,
                    })
                );
            }
            assert_eq!(carried.summary.detached_manifests, 1);
            let filter = EventFilterBox::ExecuteTrigger(
                ExecuteTriggerEventFilter::new().under_authority(new.clone()),
            );
            let mut names = Vec::new();
            storage(&carried.manifests, |_, id: ContractArtifactId, row| {
                let manifest: ContractManifest = canonical(row.unwrap(), 1)?;
                assert!(manifest.provenance.is_none());
                let [trigger] = triggers(&manifest) else {
                    panic!("the declaration is lost");
                };
                assert_eq!(trigger.authority.as_ref(), Some(&new));
                assert_eq!(trigger.filter, filter);
                names.push(trigger.id.to_string());
                Ok((id, row.map(str::to_owned)))
            })
            .unwrap();
            assert_eq!(names, ["before", "now"]);
        }
    }

    /// The old release registers accounts with larger policies than this one can hold, and takes
    /// their addresses here. It verified the signature before it stored the row.
    #[test]
    fn a_declaration_with_a_policy_above_the_limit_is_left_out() {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let artifact = ContractArtifactId::new(DataSpaceId::new(8), Hash::new(b"code"));
        let abi = Hash::new(b"old interface");
        let read = |raw: &str| inspect_metadata(raw, artifact, abi, &Addresses::new());
        // Fifty of these members are the most that this release takes.
        let large: Vec<_> = (1..=51)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa87))
            .map(|pair| pair.public_key().clone())
            .collect();
        let good = || {
            let keys = vec![key(21)];
            declaration("good", Some(address(keys.clone())), by_call(keys))
        };
        // This release cannot build the signed bytes, so no test can sign them.
        let proof = signed(1, b"the bytes of the old release");
        let source = |triggers: Vec<Trigger>| {
            let old = declaring(artifact.code_hash, abi, triggers);
            row(json::to_json(&old).unwrap(), &proof)
        };
        let by_filter = || declaration("filter", None, by_call(large.clone()));
        let by_authority = declaration(
            "authority",
            Some(address(large.clone())),
            by_call(vec![key(21)]),
        );
        let both = source(vec![by_filter(), good(), by_authority]);
        let (derived, detached, frame, signer) = read(&both).unwrap();
        assert!(detached && frame.is_empty());
        assert_eq!(signer, proof.signer);
        let manifest: ContractManifest = canonical(&derived, 1).unwrap();
        assert!(manifest.provenance.is_none());
        let [trigger] = triggers(&manifest) else {
            panic!("only the declaration without the large policy can go on");
        };
        assert_eq!(trigger.id.to_string(), "good");
        assert_eq!(trigger.authority, Some(AccountId::new(key(21))));
        // A manifest may lose its only declaration.
        let (derived, ..) = read(&source(vec![by_filter()])).unwrap();
        let manifest: ContractManifest = canonical(&derived, 1).unwrap();
        assert!(triggers(&manifest).is_empty());

        // Only this size excuses the signature. Every other check stays.
        assert_eq!(read(&source(vec![good()])), Err(918));
        let mut damaged = STANDARD.decode(by_call(large.clone())).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        let damaged = declaration("filter", None, STANDARD.encode(damaged));
        assert_eq!(read(&source(vec![damaged])), Err(917));
        let nobody = declaration("authority", Some("nobody".into()), by_call(vec![key(21)]));
        assert_eq!(read(&source(vec![nobody])), Err(917));
        let none = Addresses::new();
        let foreign = ContractArtifactId::new(DataSpaceId::new(8), Hash::new(b"other"));
        assert_eq!(inspect_metadata(&both, foreign, abi, &none), Err(913));
        let other = Hash::new(b"other");
        assert_eq!(inspect_metadata(&both, artifact, other, &none), Err(1274));
    }

    /// The old network lets keys of the first three algorithms sign a transaction. The other two
    /// can control an account.
    #[test]
    fn the_signature_of_every_kind_of_author_is_verified() {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let payload = signing_body();
        let (code, abi) = (payload.code_hash.unwrap(), payload.abi_hash.unwrap());
        let artifact = ContractArtifactId::new(DataSpaceId::new(8), code);
        let bytes = norito::encode_canonical(&payload).unwrap();
        for algorithm in [
            Algorithm::Ed25519,
            Algorithm::Secp256k1,
            Algorithm::BlsNormal,
            Algorithm::MlDsa,
            Algorithm::MlDsa87,
        ] {
            let pair = KeyPair::from_seed(vec![9; 32], algorithm);
            let sign = |body: &[u8]| ManifestProvenance {
                signer: pair.public_key().clone(),
                signature: Signature::try_new(pair.private_key(), body).unwrap(),
            };
            let source = row(json::to_json(&payload).unwrap(), &sign(&bytes));
            assert_eq!(
                inspect_metadata(&source, artifact, abi, &Addresses::new()),
                Ok((
                    source.clone(),
                    false,
                    bytes.clone(),
                    pair.public_key().clone()
                )),
                "{algorithm}"
            );
            let foreign = row(json::to_json(&payload).unwrap(), &sign(b"other bytes"));
            assert_eq!(
                inspect_metadata(&foreign, artifact, abi, &Addresses::new()),
                Err(918),
                "{algorithm}"
            );
        }
    }
}
