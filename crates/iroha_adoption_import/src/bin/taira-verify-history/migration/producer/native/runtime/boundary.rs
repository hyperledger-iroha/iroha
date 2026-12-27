//! The archive authenticates only closed decisions. A new selection needs its
//! own live support. Never reinterpret a retired signature as approval of it.
use super::{
    ChangeSetStatusV1, Checked, History, LIMIT, RootScopeV1, TAIRA_NETWORK_ID_V1, json, schedule,
};
use iroha_data_model::runtime::lifecycle::ChangeSetV1;
use sha2::{Digest, Sha256};

fn read(raw: &str) -> Checked<History> {
    if raw.is_empty() || raw.len() > LIMIT {
        return Err(1330);
    }
    json::Parser::new(raw)
        .preflight_document()
        .map_err(|_| 1330u32)?;
    let history: History = json::from_str(raw).map_err(|_| 1330u32)?;
    if json::to_json_bounded(&history, LIMIT).map_err(|_| 1330u32)? != raw {
        return Err(1330);
    }
    Ok(history)
}

/// Check the independently reconstructed lineage against the exact draft.
/// No approval, receipt, or live change record is produced by this operation.
pub(in super::super) fn review(
    retained: &str,
    draft: &ChangeSetV1,
    height: u64,
) -> Checked<String> {
    let history = read(retained)?;
    if !history.revert.is_empty()
        || history.blocks.len() != 5
        || draft.qualification != [0; 32]
        || draft.network.as_bytes() != &TAIRA_NETWORK_ID_V1
        || draft.root != RootScopeV1::Universal
        || draft.predecessor == draft.successor
        || height.checked_add(1) != Some(draft.effective_height)
        || draft.publish.len() != 7
    {
        return Err(1331);
    }
    for (key, row) in &history.blocks {
        if !matches!(row.status, ChangeSetStatusV1::Activated(h)
            if h <= height && h == row.change_set.effective_height && row.in_support_window(h))
            || row.change_set.id().map_err(|_| 1332u32)?.0 != *key
            || row.change_set.network != draft.network
            || row.change_set.root != draft.root
            || row.change_set.successor == draft.successor
            || row.change_set.predecessor == draft.successor
            || !row.attestations.is_empty()
        {
            return Err(1332);
        }
    }
    schedule(history.blocks.iter(), draft.predecessor)?;
    let bytes = norito::encode_canonical(draft).map_err(|_| 1333u32)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}
