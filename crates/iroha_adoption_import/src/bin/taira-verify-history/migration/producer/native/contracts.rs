//! Typed projections of contract and privacy tables. Schema decisions apply
//! identically to the current rows and every retained undo record.
use super::{
    TAIRA_DISCRIMINANT,
    triggers::{fields, member},
};
use iroha_data_model::account::address::ChainDiscriminantGuard;
use norito::json::{self, JsonDeserialize, JsonKeyCodec, JsonSerialize};
use std::collections::BTreeMap;

#[path = "contracts/carry.rs"]
pub(in crate::migration) mod carry;
#[path = "contracts/manifest.rs"]
mod manifest;
#[path = "contracts/privacy.rs"]
mod privacy;

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
/// Any account can store programs for the fee alone, and one of 16 MiB can have 64 MiB of text here.
/// So only the limit of the complete State stands here.
const LIMIT: usize = iroha_adoption_import::OLD_SNAPSHOT_LIMIT;

fn canonical<T: JsonDeserialize + JsonSerialize>(raw: &str, error: u32) -> Checked<T> {
    let value: T = json::from_str(raw).map_err(|_| error)?;
    if json::to_json_bounded(&value, LIMIT).map_err(|_| error)? != raw {
        return Err(error);
    }
    Ok(value)
}

#[derive(Clone, Copy)]
enum Image {
    Undo,
    Current,
}

// Authenticate the incoming key order and the full envelope (including
// tombstones). Sort by the typed output key after the ownership conversion.
fn storage<K: JsonKeyCodec + Ord + Copy>(
    raw: &str,
    mut project: impl FnMut(Image, K, Option<&str>) -> Checked<(K, Option<String>)>,
) -> Checked<String> {
    if raw.len() > LIMIT {
        return Err(920);
    }
    let root = fields(raw, 0..raw.len())?;
    if root.len() != 2 {
        return Err(921);
    }
    let mut original = String::new();
    let mut out = String::new();
    for (image, name) in [(Image::Undo, "revert"), (Image::Current, "blocks")] {
        let mut old = BTreeMap::new();
        let mut new = BTreeMap::new();
        for (key, span) in fields(raw, member(&root, name)?)? {
            let id = K::decode_json_key(&key).map_err(|_| 922u32)?;
            let row = match (image, &raw[span.clone()]) {
                (Image::Undo, "null") => None,
                (Image::Undo, _) => {
                    let wrapper = fields(raw, span)?;
                    if wrapper.len() != 1 {
                        return Err(923);
                    }
                    Some(&raw[member(&wrapper, "value")?])
                }
                (_, s) => Some(s),
            };
            let (target, value) = project(image, id, row)?;
            if row.is_some() != value.is_some()
                || old.insert(id, row).is_some()
                || new.insert(target, value).is_some()
            {
                return Err(924);
            }
        }
        write_image(&mut original, image, old)?;
        write_image(&mut out, image, new)?;
    }
    if original != raw {
        return Err(925);
    }
    Ok(out)
}
fn write_image<K: JsonKeyCodec, V: AsRef<str>>(
    out: &mut String,
    image: Image,
    rows: BTreeMap<K, Option<V>>,
) -> Checked<()> {
    let undo = matches!(image, Image::Undo);
    out.push_str(if undo {
        "{\"revert\":{"
    } else {
        ",\"blocks\":{"
    });
    for (i, (key, row)) in rows.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        key.encode_json_key(out);
        out.push(':');
        if let Some(v) = row {
            if undo {
                out.push_str("{\"value\":");
            }
            out.push_str(v.as_ref());
            if undo {
                out.push('}');
            }
        } else {
            out.push_str("null");
        }
        if out.len() > LIMIT {
            return Err(926);
        }
    }
    out.push_str(if undo { "}" } else { "}}" });
    if out.len() > LIMIT {
        return Err(926);
    }
    Ok(())
}

/// Reconcile current and rollback privacy stores under one authenticated account map.
pub(super) fn privacy(
    commitments: &str,
    roots: &str,
    nullifiers: &str,
    heads: &str,
    addresses: &Addresses,
) -> Checked<[String; 4]> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    privacy::convert(commitments, roots, nullifiers, heads, addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_core_privacy::privacy_state::{
        PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1, PrivacyRootKeyV1, PrivacyRootProvenanceV1,
    };
    const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

    #[test]
    fn typed_storage_refuses_every_other_envelope_and_key_order() {
        use iroha_data_model::smart_contract::ContractArtifactId;
        let same = |raw: &str| {
            storage(raw, |_, key: ContractArtifactId, row| {
                Ok((key, row.map(str::to_owned)))
            })
        };
        assert_eq!(same(EMPTY).unwrap(), EMPTY);
        for invalid in [
            r#"{"blocks":{},"revert":{}}"#,
            r#"{"revert":{}, "blocks":{}}"#,
            r#"{"blocks":{}}"#,
            r#"{"revert":{},"blocks":{"unscoped":{}}}"#,
            r#"{"revert":{"bad":null},"blocks":{}}"#,
            r#"{"revert":{},"blocks":{},"other":{}}"#,
        ] {
            assert!(same(invalid).is_err());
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
        // A replacement must restore the matching provenance, even at the same root.
        let prior =
            PrivacyRootProvenanceV1::governance(PrivacyRootPublicationDigestV1::new([5; 32]), 1)
                .unwrap();
        let restore = |table: &str, value: String| {
            table.replacen("null", &format!(r#"{{"value":{value}}}"#), 1)
        };
        let old_roots = restore(&roots, json::to_json(&prior).unwrap());
        assert_eq!(check(&old_roots, &missing_undo), Err(1144));
        let old_head = PrivacyRootHeadRecordV1::new(1, root, prior, None, 1).unwrap();
        let old_heads = restore(&heads, json::to_json(&old_head).unwrap());
        assert_eq!(
            check(&old_roots, &old_heads).unwrap(),
            [EMPTY, &old_roots, EMPTY, &old_heads]
        );
        let bad_count = heads.replace(r#""retained_root_count":1"#, r#""retained_root_count":2"#);
        assert_eq!(check(&roots, &bad_count), Err(1144));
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
