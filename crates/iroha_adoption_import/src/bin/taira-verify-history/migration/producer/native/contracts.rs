//! Strict readback of scope-bound contract and privacy stores.
//! No guessed data space, reserve reassignment or replacement signature.
//! The cold State reader still owns policy and cross-store admission.
use super::{
    TAIRA_DISCRIMINANT,
    owners::{key, storage, typed},
};
use iroha_core_privacy::privacy_state::{
    PrivacyCommitmentKeyV1, PrivacyNullifierKeyV1, PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1,
    PrivacyRootKeyV1, PrivacyRootProvenanceV1, PrivacyStateItemRecordV1,
};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    smart_contract::{ContractArtifactId, manifest::ContractManifest},
};
use norito::json::{self, JsonDeserialize, JsonKeyCodec, JsonSerialize, Value};
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, u32>;
const MAX_BYTES: usize = 64 << 20;

// Both undo and current images must survive native decoding and re-encoding.
// Restrict this path to schema-preserving conversions. In particular, reject
// omitted, added or changed signed fields even if a decoder offers defaults.
fn checked<K, V>(raw: &str, mut inspect: impl FnMut(&K, &V) -> Checked<()>) -> Checked<String>
where
    K: JsonKeyCodec + Ord,
    V: JsonDeserialize + JsonSerialize,
{
    if raw.len() > MAX_BYTES {
        return Err(1120);
    }
    let original: Value = json::from_str(raw).map_err(|_| 1121u32)?;
    let root = original.as_object().ok_or(1122u32)?;
    if root.len() != 2 {
        return Err(1123);
    }
    let result = storage(root, key::<K>, |id, v| {
        let row = typed::<V>(v)?;
        inspect(id, &row)?;
        Ok(row)
    })?;
    if result != raw {
        return Err(1125);
    }
    Ok(result)
}

pub(super) fn convert(
    name: &str,
    raw: &str,
    _addresses: &BTreeMap<String, String>,
) -> Checked<String> {
    if name != "contract_manifests" {
        return Err(1126);
    }
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    checked::<ContractArtifactId, ContractManifest>(raw, |id, row| {
        if row.code_hash != Some(id.code_hash) || row.abi_hash.is_none() {
            return Err(1127);
        }
        let provenance = row.provenance.as_ref().ok_or(1128u32)?;
        let bytes = norito::encode_canonical(&row.signature_payload()).map_err(|_| 1129u32)?;
        provenance
            .signature
            .verify(&provenance.signer, &bytes)
            .map_err(|_| 1130u32)
    })
}

fn items<K: JsonKeyCodec + Ord>(
    raw: &str,
    addresses: &BTreeMap<String, String>,
) -> Checked<String> {
    checked::<K, PrivacyStateItemRecordV1>(raw, |_, row| {
        row.validate().map_err(|_| 1131u32)?;
        if let Some((asset, _)) = row.public_reserve_custody_ref() {
            let account = asset.account().to_string();
            if !addresses.values().any(|owner| owner == &account) {
                return Err(1132);
            }
        }
        Ok(())
    })
}

// Require each head and its exact provenance in the same root store and
// reconcile both the current and reconstructed rollback images.
fn images<K: JsonKeyCodec + Ord + Clone, V: JsonDeserialize + JsonSerialize + Clone>(
    raw: &str,
) -> Checked<[BTreeMap<K, V>; 2]> {
    let data: Value = json::from_str(raw).map_err(|_| 1133u32)?;
    let root = data.as_object().ok_or(1134u32)?;
    let rows = |name: &str| root.get(name).and_then(Value::as_object).ok_or(1135u32);
    let mut now = BTreeMap::new();
    for (k, v) in rows("blocks")? {
        if now.insert(key::<K>(k)?, typed::<V>(v.clone())?).is_some() {
            return Err(1136);
        }
    }
    let mut before = now.clone();
    for (k, v) in rows("revert")? {
        let id = key::<K>(k)?;
        match v {
            Value::Null => {
                before.remove(&id);
            }
            Value::Object(w) if w.len() == 1 => {
                let previous = w.get("value").ok_or(1137u32)?;
                before.insert(id, typed::<V>(previous.clone())?);
            }
            _ => return Err(1137),
        }
    }
    Ok([now, before])
}

pub(super) fn privacy(
    commitments: &str,
    roots: &str,
    nullifiers: &str,
    heads: &str,
    addresses: &BTreeMap<String, String>,
) -> Checked<[String; 4]> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let commitments = items::<PrivacyCommitmentKeyV1>(commitments, addresses)?;
    let nullifiers = items::<PrivacyNullifierKeyV1>(nullifiers, addresses)?;
    let roots = checked::<PrivacyRootKeyV1, PrivacyRootProvenanceV1>(roots, |_, v| {
        v.validate().map_err(|_| 1138u32)
    })?;
    let heads = checked::<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>(heads, |_, v| {
        v.validate().map_err(|_| 1139u32)
    })?;
    for (history, current) in images::<PrivacyRootKeyV1, PrivacyRootProvenanceV1>(&roots)?
        .into_iter()
        .zip(images::<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>(
            &heads,
        )?)
    {
        let mut epochs: BTreeMap<_, BTreeSet<u64>> = BTreeMap::new();
        for k in history.keys() {
            let id = PrivacyRootHeadKeyV1::new(k.namespace(), k.role()).map_err(|_| 1140u32)?;
            let head = current.get(&id).ok_or(1141u32)?;
            if k.epoch() > head.epoch() {
                return Err(1142);
            }
            if !epochs.entry(id).or_default().insert(k.epoch()) {
                return Err(1145);
            }
        }
        for (id, head) in current {
            let key = PrivacyRootKeyV1::new(id.namespace(), id.role(), head.epoch(), head.root())
                .map_err(|_| 1143u32)?;
            if history.get(&key) != Some(head.provenance())
                || epochs.get(&id).map(BTreeSet::len) != Some(head.retained_root_count() as usize)
            {
                return Err(1144);
            }
        }
    }
    Ok([commitments, roots, nullifiers, heads])
}

#[cfg(test)]
mod tests {
    use super::*;
    const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

    #[test]
    fn signed_manifest_is_bound_to_its_content_and_artifact_in_both_images() {
        use iroha_core::state::AllocationBudget;
        use iroha_crypto::{Algorithm, Hash, KeyPair};
        use iroha_model_base::topology::DataSpaceId;
        const LIMIT: usize = 1 << 16;
        let pool = AllocationBudget::new(2 * LIMIT);
        let _output = pool.try_reserve_bytes(LIMIT).unwrap();
        let context = norito::core::DecodeBudgetContext::try_new_owned(
            norito::DecodeLimits::new(LIMIT, LIMIT, LIMIT, LIMIT, 256),
            &pool,
        )
        .unwrap();
        let pair = KeyPair::from_seed(vec![12; 32], Algorithm::Ed25519);
        let hash = Hash::new(b"fixture-code");
        let mut row = ContractManifest {
            seiyaku_name: Some("fixture".into()),
            code_hash: Some(hash),
            abi_hash: Some(Hash::new(b"abi")),
            compiler_fingerprint: None,
            features_bitmap: Some(0),
            access_set_hints: None,
            permissions: vec![],
            events: vec![],
            entrypoints: None,
            states: None,
            error_types: None,
            enum_types: vec![],
            error_messages: None,
            kotoba: None,
            provenance: None,
        }
        .try_signed(&context, LIMIT, &pair)
        .unwrap();
        let encode = |hash, row: &ContractManifest| {
            let mut key = String::new();
            ContractArtifactId::new(DataSpaceId::new(8), hash).encode_json_key(&mut key);
            let value = json::to_json_bounded(row, MAX_BYTES).unwrap();
            format!(r#"{{"revert":{{{key}:{{"value":{value}}}}},"blocks":{{{key}:{value}}}}}"#)
        };
        let verify = |raw: &str| convert("contract_manifests", raw, &BTreeMap::new());
        let text = encode(hash, &row);
        assert_eq!(verify(&text).unwrap(), text);
        assert!(verify(&encode(Hash::new(b"different"), &row)).is_err());
        assert!(verify(&text.replacen("fixture", "changed", 1)).is_err());
        row.abi_hash = Some(Hash::new(b"other"));
        assert!(verify(&encode(hash, &row)).is_err());
    }

    #[test]
    fn binds_manifest_scope_and_preserves_both_empty_images() {
        let owners = BTreeMap::new();
        assert_eq!(
            convert("contract_manifests", EMPTY, &owners).unwrap(),
            EMPTY
        );
        assert!(convert("contract_code", EMPTY, &owners).is_err());
        for invalid in [
            r#"{"blocks":{},"revert":{}}"#,
            r#"{"revert":{}, "blocks":{}}"#,
            r#"{"blocks":{}}"#,
            r#"{"revert":{},"blocks":{"unscoped":{}}}"#,
            r#"{"revert":{"bad":null},"blocks":{}}"#,
            r#"{"revert":{},"blocks":{},"other":{}}"#,
        ] {
            assert!(convert("contract_manifests", invalid, &owners).is_err());
        }
    }

    #[test]
    fn privacy_root_and_head_must_agree_before_and_after_rollback() {
        use iroha_data_model::privacy::{
            PrivacyIssuerIdV1, PrivacyIssuerPolicyNamespaceV1, PrivacyNamespaceScopeV1,
            PrivacyPolicyIdV1, PrivacyRootPublicationDigestV1, PrivacyRootRoleV1, PrivacyRootV1,
            PrivacyRuntimeNamespaceV1, PrivacyRuntimeProtocolIdV1,
        };

        let namespace = PrivacyRuntimeNamespaceV1::new(
            PrivacyRuntimeProtocolIdV1::IrohaBootleLanternAnoncredV1,
            PrivacyNamespaceScopeV1::IssuerPolicy(PrivacyIssuerPolicyNamespaceV1 {
                issuer_id: PrivacyIssuerIdV1::new([1; 32]),
                policy_id: PrivacyPolicyIdV1::new([2; 32]),
            }),
        );
        let role = PrivacyRootRoleV1::Revocation;
        let root = PrivacyRootV1::new([3; 32]);
        let provenance =
            PrivacyRootProvenanceV1::governance(PrivacyRootPublicationDigestV1::new([4; 32]), 1)
                .unwrap();
        let head = PrivacyRootHeadRecordV1::new(1, root, provenance.clone(), None, 1).unwrap();
        let mut root_key = String::new();
        let mut head_key = String::new();
        PrivacyRootKeyV1::new(namespace, role, 1, root)
            .unwrap()
            .encode_json_key(&mut root_key);
        PrivacyRootHeadKeyV1::new(namespace, role)
            .unwrap()
            .encode_json_key(&mut head_key);
        let roots = format!(
            r#"{{"revert":{{{root_key}:null}},"blocks":{{{root_key}:{}}}}}"#,
            json::to_json(&provenance).unwrap()
        );
        let heads = format!(
            r#"{{"revert":{{{head_key}:null}},"blocks":{{{head_key}:{}}}}}"#,
            json::to_json(&head).unwrap()
        );
        let check = |roots, heads| privacy(EMPTY, roots, EMPTY, heads, &BTreeMap::new());
        assert_eq!(
            check(&roots, &heads).unwrap(),
            [EMPTY, &roots, EMPTY, &heads]
        );
        assert_eq!(check(&roots, EMPTY), Err(1141));
        assert_eq!(check(EMPTY, &heads), Err(1144));
        // Both current stores still agree, but rollback would leave an orphaned head.
        let missing_undo = heads.replace(&format!("{head_key}:null"), "");
        assert_eq!(check(&roots, &missing_undo), Err(1144));
    }

    #[test]
    fn never_accepts_partial_privacy_tables() {
        let owners = BTreeMap::new();
        assert_eq!(
            privacy(EMPTY, EMPTY, EMPTY, EMPTY, &owners).unwrap(),
            [EMPTY; 4]
        );
        for i in 0..4 {
            let mut tables = [EMPTY; 4];
            tables[i] = r#"{"blocks":{},"revert":{"invalid":{}}}"#;
            let [a, b, c, d] = tables;
            assert!(privacy(a, b, c, d, &owners).is_err());
        }
    }
}
