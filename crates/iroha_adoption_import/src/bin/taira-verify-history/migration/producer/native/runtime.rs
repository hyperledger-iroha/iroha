//! One-way audit of completed upgrades on the fixed historical Taira committee.
//! The archived snapshot is the permanent record of the original support
//! signatures. They included a committee digest and cannot be reused as current
//! attestations, even for the same change. No pending upgrade is translatable.
use iroha_crypto::{PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{RootSelectionV1, SelectionId},
        lifecycle::{
            ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, RootScopeV1,
            SUPPORT_ATTESTATION_DOMAIN, SupportAttestationV1, committee_digest,
        },
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use norito::json::{self, JsonKeyCodec, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};
type Checked<T> = Result<T, u32>;

#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::runtime::lifecycle::SupportAttestationV1")]
struct OriginalSupport {
    network: NetworkId,
    root: RootScopeV1,
    change_set: ChangeSetId,
    predecessor: SelectionId,
    successor: SelectionId,
    committee: [u8; 32],
    tested_checkpoint: u64,
    valid_from: u64,
    valid_until: u64,
    release: [u8; 32],
    validator: PublicKey,
}

fn hex_digest(raw: &Value) -> Checked<[u8; 32]> {
    let text = raw.as_str().ok_or(1110u32)?;
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| 1111u32)?;
    if hex::encode(bytes) != text {
        return Err(1112);
    }
    Ok(bytes)
}

fn verify_support(
    signed: &Value,
    record: &ChangeSetRecordV1,
    id: ChangeSetId,
    committee: [u8; 32],
) -> Checked<PublicKey> {
    let map = signed.as_object().filter(|x| x.len() == 2).ok_or(1113u32)?;
    let signature: Signature =
        json::from_value(map.get("signature").ok_or(1114u32)?.clone()).map_err(|_| 1115u32)?;
    let mut body = map.get("attestation").ok_or(1116u32)?.clone();
    let Value::Object(fields) = &mut body else {
        return Err(1117);
    };
    let claimed = fields.remove("committee").ok_or(1118u32)?;
    if hex_digest(&claimed)? != committee {
        return Err(1119);
    }
    let a: SupportAttestationV1 = json::from_value(body.clone()).map_err(|_| 1120u32)?;
    let change = &record.change_set;
    if json::to_value(&a).map_err(|_| 1121u32)? != body
        || !a.counts_for(id, change.effective_height)
        || a.network != change.network
        || a.root != change.root
        || a.predecessor != change.predecessor
        || a.successor != change.successor
        || a.tested_checkpoint >= change.effective_height
        || a.release == [0; 32]
    {
        return Err(1122);
    }
    let original = OriginalSupport {
        network: a.network,
        root: a.root,
        change_set: id,
        predecessor: a.predecessor,
        successor: a.successor,
        committee,
        tested_checkpoint: a.tested_checkpoint,
        valid_from: a.valid_from,
        valid_until: a.valid_until,
        release: a.release,
        validator: a.validator,
    };
    let transcript = norito::encode_canonical_with_prefix(&original, SUPPORT_ATTESTATION_DOMAIN)
        .map_err(|_| 1123u32)?;
    signature
        .verify(&original.validator, &transcript)
        .map_err(|_| 1124u32)?;
    Ok(original.validator)
}

fn completed(input: &Value, height: u64) -> Checked<(ChangeSetRecordV1, Vec<Value>)> {
    let Value::Object(mut fields) = input.clone() else {
        return Err(1125);
    };
    let Some(Value::Array(old)) = fields.remove("attestations") else {
        return Err(1126);
    };
    if old.len() != 4 || fields.len() != 6 || fields.contains_key("support_window_blocks") {
        return Err(1127);
    }
    // Before support windows, activation was legal only at the named block.
    fields.insert(
        "support_window_blocks".into(),
        json::to_value(&NonZeroU64::MIN).map_err(|_| 1128u32)?,
    );
    fields.insert("attestations".into(), Value::Array(vec![]));
    let value = Value::Object(fields);
    let row: ChangeSetRecordV1 = json::from_value(value.clone()).map_err(|_| 1129u32)?;
    let at = row.change_set.effective_height;
    if row.status != ChangeSetStatusV1::Activated(at)
        || row.change_set.root != RootScopeV1::Universal
        || row.change_set.network.as_bytes() != &TAIRA_NETWORK_ID_V1
        || at > height
        || row.approved_height >= at
        || row.approved_ms < row.proposed_ms
        || json::to_value(&row).map_err(|_| 1130u32)? != value
    {
        return Err(1131);
    }
    Ok((row, old))
}

pub(super) fn convert(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<String> {
    let expected: BTreeSet<_> = committee.iter().cloned().collect();
    if committee.len() != 4 || expected.len() != 4 {
        return Err(1132);
    }
    let digest = committee_digest(committee).map_err(|_| 1133u32)?;
    let cell: Value = json::from_str(selection).map_err(|_| 1134u32)?;
    if cell.get("revert") != Some(&Value::Null) {
        return Err(1135);
    }
    let selected: RootSelectionV1 =
        json::from_value(cell.get("blocks").ok_or(1136u32)?.clone()).map_err(|_| 1137u32)?;
    let table: Value = json::from_str(raw).map_err(|_| 1138u32)?;
    if table.as_object().is_none_or(|m| m.len() != 2)
        || table.get("revert") != Some(&Value::Object(json::Map::new()))
    {
        return Err(1139);
    }
    let before = table
        .get("blocks")
        .and_then(Value::as_object)
        .filter(|m| m.len() == 5)
        .ok_or(1140u32)?;
    let mut records = BTreeMap::new();
    let mut order = BTreeMap::new();
    for (key, record) in before {
        let id = ChangeSetId::decode_json_key(key).map_err(|_| 1141u32)?;
        let (row, originals) = completed(record, height)?;
        if row.change_set.id().map_err(|_| 1142u32)? != id {
            return Err(1143);
        }
        let keys = originals
            .iter()
            .map(|s| verify_support(s, &row, id, digest))
            .collect::<Checked<Vec<_>>>()?;
        if !keys.iter().eq(expected.iter()) {
            return Err(1144);
        }
        let c = &row.change_set;
        if order
            .insert(c.effective_height, (c.predecessor, c.successor))
            .is_some()
            || records.insert(id, row).is_some()
        {
            return Err(1145);
        }
    }
    let mut tip = None;
    for (prev, next) in order.values() {
        if tip.is_some_and(|t| t != *prev) {
            return Err(1146);
        }
        tip = Some(*next);
    }
    if tip != Some(selected.id().map_err(|_| 1147u32)?) {
        return Err(1148);
    }
    let mut out = String::from(r#"{"revert":{},"blocks":{"#);
    for (i, (id, record)) in records.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        id.encode_json_key(&mut out);
        out.push(':');
        out.push_str(&json::to_json_bounded(record, super::MAX_FILE).map_err(|_| 1149u32)?);
    }
    out.push_str("}}");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_canonical_committee_commitments() {
        let value = |s: &str| Value::String(s.into());
        assert_eq!(hex_digest(&value(&"ab".repeat(32))), Ok([0xab; 32]));
        for text in ["AB".repeat(32), "aa".repeat(31), "".into()] {
            assert!(hex_digest(&value(&text)).is_err());
        }
    }
    #[test]
    fn no_authority_from_pending_or_relabelled_support() {
        assert!(
            completed(
                &norito::json!({"attestations":[null,null,null,null],"support_window_blocks":1}),
                10
            )
            .is_err()
        );
        assert!(convert("{}", "{}", 2, &[]).is_err());
    }
}
