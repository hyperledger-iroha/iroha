//! Detached author review. A native manifest signature identifies its target
//! alone, so it is insufficient to authorize the migration of a specific
//! source row. Each author also signs a separate, domain-bound origin record.
//! Both signing preimages are reconstructed from verified inputs on readback.
use super::super::{LIMIT, canonical};
use super::{Audit, Checked, ContractAddress, ContractManifest, Draft, Key, Signed};
use iroha_crypto::{PublicKey, Signature};
use iroha_data_model::{
    smart_contract::manifest::ManifestProvenance, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use norito::{
    codec::Encode,
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const DOMAIN: &[u8] = b"iroha:taira:consent-to-contract-projection:v1\0";

#[derive(Encode, JsonSerialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContractOriginV1")]
struct Origin {
    network: [u8; 32],
    projection: [u8; 32],
    row_sha256: [u8; 32],
    original_payload_sha256: [u8; 32],
    original_signer: PublicKey,
    source: Key,
    target: Key,
    predecessor_cycle_limit: u64,
    instances: Vec<ContractAddress>,
    manifest_payload_sha256: [u8; 32],
}

#[derive(JsonSerialize)]
struct Request {
    origin: Origin,
    manifest: ContractManifest,
    manifest_payload_hex: String,
    origin_payload_hex: String,
}

#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Approval {
    manifest: ManifestProvenance,
    origin: Signature,
}

#[derive(JsonSerialize)]
struct Receipt {
    projection_sha256: String,
    approvals_sha256: String,
    verified_origins: usize,
    distinct_manifests: usize,
    instance_bindings: usize,
    target_sha256: Option<Vec<String>>,
}

type Requests = BTreeMap<String, Request>;
type Approvals = BTreeMap<String, Approval>;

fn request(
    projection: [u8; 32],
    source: Key,
    original: &Signed,
    target: Key,
    draft: &Draft,
    instances: Vec<ContractAddress>,
) -> Checked<Request> {
    if source == target
        || source.dataspace_id != target.dataspace_id
        || original.view.code_hash != Some(source.code_hash)
        || draft.manifest.code_hash != Some(target.code_hash)
        || draft.manifest.provenance.is_some()
    {
        return Err(1533);
    }
    let body =
        norito::encode_canonical(&draft.manifest.signature_payload()).map_err(|_| 1533u32)?;
    if original.frame == body {
        return Err(1533);
    }
    let origin = Origin {
        network: TAIRA_NETWORK_ID_V1,
        projection,
        row_sha256: original.row,
        original_payload_sha256: Sha256::digest(&original.frame).into(),
        original_signer: original.signer.clone(),
        source,
        target,
        predecessor_cycle_limit: draft.limit,
        instances,
        manifest_payload_sha256: Sha256::digest(&body).into(),
    };
    let consent = norito::encode_canonical_with_prefix(&origin, DOMAIN).map_err(|_| 1533u32)?;
    Ok(Request {
        origin,
        manifest: draft.manifest.clone(),
        manifest_payload_hex: hex::encode(body),
        origin_payload_hex: hex::encode(consent),
    })
}

fn verify(requests: &Requests, raw: &str) -> Checked<Approvals> {
    if raw.len() > LIMIT || requests.is_empty() {
        return Err(1534);
    }
    let approvals: Approvals = canonical(raw, 1534)?;
    if !approvals.keys().eq(requests.keys()) {
        return Err(1535);
    }
    for (id, request) in requests {
        let approval = &approvals[id];
        let signer = &request.origin.original_signer;
        if &approval.manifest.signer != signer {
            return Err(1536);
        }
        let body = hex::decode(&request.manifest_payload_hex).map_err(|_| 1533u32)?;
        approval
            .manifest
            .signature
            .verify(signer, &body)
            .map_err(|_| 1536u32)?;
        let consent = hex::decode(&request.origin_payload_hex).map_err(|_| 1533u32)?;
        approval
            .origin
            .verify(signer, &consent)
            .map_err(|_| 1537u32)?;
    }
    Ok(approvals)
}

// Only an untouched migrated table is specified. A rollback entry would
// need a separately verified historical representation and authorization.
// Compare canonical bytes to reject extra rows, reordering and duplicate keys.
fn exact<K: json::JsonKeyCodec>(raw: &str, rows: BTreeMap<K, Option<String>>) -> Checked<()> {
    if raw.len() > LIMIT {
        return Err(1539);
    }
    let mut expected = String::from(r#"{"revert":{}"#);
    super::super::write_image(&mut expected, super::super::Image::Current, rows)
        .map_err(|_| 1539u32)?;
    if raw != expected {
        return Err(1539);
    }
    Ok(())
}

impl Audit {
    fn verify_target(&self, approvals: &Approvals, raw: [&str; 3]) -> Checked<[String; 3]> {
        let mut code = BTreeMap::new();
        let mut manifests = BTreeMap::new();
        for (target, draft) in &self.drafts {
            let sources: Vec<_> = self
                .targets
                .iter()
                .filter_map(|(from, to)| (to == target).then_some(*from))
                .collect();
            let origin = match sources.as_slice() {
                [single] => *single,
                _ => {
                    // A detached registration cannot displace an active signer.
                    // Every detached origin still required its own consent above.
                    let mut active = sources
                        .iter()
                        .filter(|key| self.bindings.values().any(|source| source == *key));
                    let live = *active.next().ok_or(1539u32)?;
                    if active.next().is_some() {
                        return Err(1539);
                    }
                    live
                }
            };
            let id = hex::encode(self.signed[&origin].row);
            let proof = approvals.get(&id).ok_or(1539u32)?;
            let mut manifest = draft.manifest.clone();
            manifest.provenance = Some(proof.manifest.clone());
            code.insert(
                *target,
                Some(json::to_json_bounded(&draft.code, LIMIT).map_err(|_| 1539u32)?),
            );
            manifests.insert(
                *target,
                Some(json::to_json_bounded(&manifest, LIMIT).map_err(|_| 1539u32)?),
            );
        }
        let mut instances = BTreeMap::new();
        for (address, source) in &self.bindings {
            let row = json::to_json(&self.targets[source].code_hash).map_err(|_| 1539u32)?;
            instances.insert(address.to_string(), Some(row));
        }
        exact(raw[0], code)?;
        exact(raw[1], manifests)?;
        exact(raw[2], instances)?;
        Ok(raw.map(|row| hex::encode(Sha256::digest(row.as_bytes()))))
    }

    fn requests(&self, expected: [u8; 32]) -> Checked<Requests> {
        if self.summary.commitment != expected
            || expected == [0; 32]
            || self.summary.unmapped_literals != 0
        {
            return Err(1532);
        }
        let mut rows = Requests::new();
        for (source, target) in &self.targets {
            let signed = &self.signed[source];
            let addresses = self
                .bindings
                .iter()
                .filter(|(_, key)| *key == source)
                .map(|(a, _)| a.clone())
                .collect();
            let row = request(
                expected,
                *source,
                signed,
                *target,
                &self.drafts[target],
                addresses,
            )?;
            if rows.insert(hex::encode(signed.row), row).is_some() {
                return Err(1533);
            }
        }
        if rows.len() != self.summary.manifests {
            return Err(1533);
        }
        Ok(rows)
    }

    pub(in super::super) fn authors(
        &self,
        expected: [u8; 32],
        approvals: Option<&str>,
        target: Option<[&str; 3]>,
    ) -> Checked<String> {
        let requests = self.requests(expected)?;
        let Some(raw) = approvals else {
            if target.is_some() {
                return Err(1539);
            }
            return json::to_json_bounded(&requests, LIMIT).map_err(|_| 1533);
        };
        let proofs = verify(&requests, raw)?;
        let target_sha256 = target
            .map(|rows| self.verify_target(&proofs, rows))
            .transpose()?;
        let receipt = Receipt {
            projection_sha256: hex::encode(expected),
            approvals_sha256: hex::encode(Sha256::digest(raw.as_bytes())),
            verified_origins: requests.len(),
            distinct_manifests: self.drafts.len(),
            instance_bindings: self.bindings.len(),
            target_sha256: target_sha256.map(Vec::from),
        };
        json::to_json(&receipt).map_err(|_| 1538)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Projection, contract_code_hash};
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        account::AccountId,
        block::BlockHeader,
        events::{
            EventFilterBox,
            time::{ExecutionTime, TimeEventFilter},
        },
        id::NetworkId,
        smart_contract::manifest::{
            EntryPointKind, EntrypointAuthorizationV1, EntrypointDescriptor, TriggerCallback,
            TriggerDescriptor,
        },
        trigger::action::Repeats,
    };
    use iroha_model_base::{metadata::Metadata, topology::DataSpaceId};
    use norito::json::JsonKeyCodec as _;

    const PIN: [u8; 32] = [21; 32];
    fn pair(n: u8) -> KeyPair {
        KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
    }
    fn code_id(data: &[u8]) -> Key {
        Key::new(DataSpaceId::UNIVERSAL, contract_code_hash(data))
    }
    fn sample(detached: u8) -> Audit {
        let deployed = code_id(b"before");
        let archive = code_id(b"archive");
        let target = code_id(b"shared");
        let caller = AccountId::new(pair(1).public_key().clone());
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"test"),
        ));
        let address =
            ContractAddress::derive(&network, &caller, 1, DataSpaceId::UNIVERSAL).unwrap();
        let manifest = ContractManifest {
            seiyaku_name: Some("test".into()),
            code_hash: Some(target.code_hash),
            abi_hash: Some(Hash::new(b"current")),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            permissions: vec![],
            events: vec![],
            entrypoints: Some(vec![EntrypointDescriptor {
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
                triggers: vec![TriggerDescriptor {
                    id: "test".parse().unwrap(),
                    repeats: Repeats::Exactly(1),
                    filter: EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::PreCommit)),
                    authority: Some(caller),
                    metadata: Metadata::default(),
                    callback: TriggerCallback {
                        namespace: None,
                        entrypoint: "run".into(),
                    },
                }],
            }]),
            states: None,
            error_types: None,
            enum_types: vec![],
            error_messages: None,
            kotoba: None,
            provenance: None,
        };
        let mut signed = BTreeMap::new();
        for (key, n, signer) in [(deployed, 1, 1), (archive, 2, detached)] {
            let mut view = manifest.clone();
            view.code_hash = Some(key.code_hash);
            signed.insert(
                key,
                Signed {
                    row: [n; 32],
                    frame: norito::encode_canonical(&view.signature_payload()).unwrap(),
                    signer: pair(signer).public_key().clone(),
                    view,
                },
            );
        }
        Audit {
            summary: Projection {
                commitment: PIN,
                bound_commitment: [0; 32],
                code: 2,
                manifests: 2,
                distinct: 1,
                bindings: 1,
                bound: 1,
                unbound: 1,
                caps: 2,
                unmapped_literals: 0,
            },
            signed,
            drafts: BTreeMap::from([(
                target,
                Draft {
                    code: b"shared".to_vec(),
                    manifest,
                    limit: 20,
                    unmapped: 0,
                },
            )]),
            targets: BTreeMap::from([(deployed, target), (archive, target)]),
            bindings: BTreeMap::from([(address, deployed)]),
        }
    }

    fn approve(rows: &Requests, detached: u8) -> Approvals {
        rows.iter()
            .map(|(id, request)| {
                let key = pair(if request.origin.instances.is_empty() {
                    detached
                } else {
                    1
                });
                let sign = |message: &str| {
                    Signature::try_new(key.private_key(), &hex::decode(message).unwrap()).unwrap()
                };
                (
                    id.clone(),
                    Approval {
                        manifest: ManifestProvenance {
                            signer: key.public_key().clone(),
                            signature: sign(&request.manifest_payload_hex),
                        },
                        origin: sign(&request.origin_payload_hex),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn two_source_rows_need_two_consents_even_with_same_signer_and_target() {
        let audit = sample(1);
        let rows = audit.requests(PIN).unwrap();
        let active = hex::encode([1; 32]);
        let archived = hex::encode([2; 32]);
        assert_eq!(
            rows[&active].manifest_payload_hex,
            rows[&archived].manifest_payload_hex
        );
        assert_ne!(
            rows[&active].origin_payload_hex,
            rows[&archived].origin_payload_hex
        );
        let mut proofs = approve(&rows, 1);
        let raw = json::to_json(&proofs).unwrap();
        assert!(audit.authors(PIN, Some(&raw), None).is_ok());
        assert_eq!(audit.authors([0; 32], Some(&raw), None), Err(1532));
        assert_eq!(
            audit.authors(PIN, Some(&(raw.clone() + " ")), None),
            Err(1534)
        );
        let check =
            |proofs: &Approvals| audit.authors(PIN, Some(&json::to_json(proofs).unwrap()), None);
        proofs.get_mut(&archived).unwrap().origin = proofs[&active].origin.clone();
        assert_eq!(check(&proofs), Err(1537));
        proofs.remove(&archived);
        assert_eq!(check(&proofs), Err(1535));
        assert_eq!(check(&approve(&rows, 2)), Err(1536));
        let mut other = sample(1);
        other.drafts.values_mut().next().unwrap().limit = 21;
        assert_eq!(other.authors(PIN, Some(&raw), None), Err(1537));
        let mut wrong = approve(&rows, 1);
        wrong.get_mut(&active).unwrap().manifest.signature = wrong[&active].origin.clone();
        assert_eq!(check(&wrong), Err(1536));
    }

    #[test]
    fn verifies_only_the_exact_active_target_and_untouched_tables() {
        let audit = sample(2);
        let rows = audit.requests(PIN).unwrap();
        let grants = approve(&rows, 2);
        let raw = json::to_json(&grants).unwrap();
        let live = &rows[&hex::encode([1; 32])];
        let mut key = String::new();
        live.origin.target.encode_json_key(&mut key);
        let store =
            |key: &str, body: String| format!(r#"{{"revert":{{}},"blocks":{{{key}:{body}}}}}"#);
        let code = store(&key, json::to_json(&b"shared".to_vec()).unwrap());
        let manifest = |signer: u8, changed: bool| {
            let mut draft = live.manifest.clone();
            draft.provenance = Some(grants[&hex::encode([signer; 32])].manifest.clone());
            if changed {
                draft.entrypoints.as_mut().unwrap()[0].triggers[0].authority = None;
            }
            store(&key, json::to_json(&draft).unwrap())
        };
        let deployed = manifest(1, false);
        let instances = store(
            &json::to_json(&live.origin.instances[0]).unwrap(),
            json::to_json(&live.origin.target.code_hash).unwrap(),
        );
        let check = |c: &str, m: &str, i: &str| audit.authors(PIN, Some(&raw), Some([c, m, i]));
        assert!(check(&code, &deployed, &instances).is_ok());
        assert_eq!(check(&code, &manifest(2, false), &instances), Err(1539));
        assert_eq!(check(&code, &manifest(1, true), &instances), Err(1539));
        let empty = r#"{"revert":{},"blocks":{}}"#;
        assert_eq!(check(empty, &deployed, &instances), Err(1539));
        assert_eq!(check(&code, empty, &instances), Err(1539));
        assert_eq!(check(&code, &deployed, empty), Err(1539));
        let undo = code.replacen("{}", r#"{"unknown":null}"#, 1);
        assert_eq!(check(&undo, &deployed, &instances), Err(1539));
        assert_eq!(
            audit.authors(PIN, None, Some([&code, &deployed, &instances])),
            Err(1539)
        );
    }
}
