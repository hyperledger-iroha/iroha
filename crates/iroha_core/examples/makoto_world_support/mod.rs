//! Shared reporting for independently projected complete World snapshots.
use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{WorldStateElementKindV1, WorldStateSnapshotV1};
use std::collections::{BTreeMap, BTreeSet};

pub type Rows = BTreeMap<(String, WorldStateElementKindV1, Option<Hash>), Hash>;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn rows(snapshot: &WorldStateSnapshotV1) -> Rows {
    snapshot
        .entries
        .iter()
        .map(|row| {
            (
                (row.field_id.clone(), row.kind, row.key_hash),
                row.value_hash,
            )
        })
        .collect()
}

pub fn changes(before: &Rows, after: &Rows) -> Vec<norito::json::Value> {
    let keys = before.keys().chain(after.keys()).collect::<BTreeSet<_>>();
    let mut result = Vec::new();
    for key in keys {
        if before.get(key) != after.get(key) {
            result.push(norito::json!({
                "field": (key.0.clone()),
                "key": (key.2.map(|hash| hex(hash.as_ref()))),
                "before": (before.get(key).map(|hash| hex(hash.as_ref()))),
                "after": (after.get(key).map(|hash| hex(hash.as_ref()))),
            }));
        }
    }
    result
}
