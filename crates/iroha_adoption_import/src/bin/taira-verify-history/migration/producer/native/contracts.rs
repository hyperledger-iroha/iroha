//! Typed projections of contract and privacy tables. Schema decisions apply
//! identically to the current rows and every retained undo record.
use super::{
    TAIRA_DISCRIMINANT,
    triggers::{fields, member},
};
use iroha_data_model::account::address::ChainDiscriminantGuard;
use norito::json::{self, JsonDeserialize, JsonKeyCodec, JsonSerialize};
use std::collections::BTreeMap;

#[path = "contracts/manifest.rs"]
mod manifest;
pub(super) use manifest::Review;
#[path = "contracts/privacy.rs"]
mod orchard;

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;
const LIMIT: usize = 64 << 20;

fn canonical<T: JsonDeserialize + JsonSerialize>(raw: &str, error: u32) -> Checked<T> {
    let value: T = json::from_str(raw).map_err(|_| error)?;
    if json::to_json_bounded(&value, LIMIT).map_err(|_| error)? != raw {
        return Err(error);
    }
    Ok(value)
}

// Authenticate the incoming key order and the full envelope (including
// tombstones). Sort by the typed output key after the ownership conversion.
fn storage<K: JsonKeyCodec + Ord + Copy>(
    raw: &str,
    mut project: impl FnMut(K, Option<&str>) -> Checked<(K, Option<String>)>,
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
    for image in ["revert", "blocks"] {
        let mut old = BTreeMap::new();
        let mut new = BTreeMap::new();
        for (key, span) in fields(raw, member(&root, image)?)? {
            let id = K::decode_json_key(&key).map_err(|_| 922u32)?;
            let row = match (image, &raw[span.clone()]) {
                ("revert", "null") => None,
                ("revert", _) => {
                    let wrapper = fields(raw, span)?;
                    if wrapper.len() != 1 {
                        return Err(923);
                    }
                    Some(&raw[member(&wrapper, "value")?])
                }
                (_, s) => Some(s),
            };
            let (target, value) = project(id, row)?;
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
    image: &str,
    rows: BTreeMap<K, Option<V>>,
) -> Checked<()> {
    let undo = image == "revert";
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

/// Verify all immutable signed manifest rows before allowing a projection.
pub(super) fn convert(
    name: &str,
    raw: &str,
    addresses: &Addresses,
    review: &mut Review,
) -> Checked<String> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    if name != "contract_manifests" {
        return Err(910);
    }
    manifest::convert(raw, addresses, review)
}

/// Link the four affected stores through a single, verified bootstrap mapping.
pub(super) fn privacy(
    commitments: &str,
    roots: &str,
    nullifiers: &str,
    heads: &str,
    addresses: &Addresses,
) -> Checked<[String; 4]> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    orchard::convert(commitments, roots, nullifiers, heads, addresses)
}
