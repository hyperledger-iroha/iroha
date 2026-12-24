//! Verify Taira's signed runtime history and selection without changing the donor.
//! The next committee alone cannot authenticate past elections, policy, block
//! time or the published runtime definitions.

use iroha_crypto::PublicKey;
use iroha_data_model::{
    runtime::{
        definition::{RootSelectionV1, SelectionId},
        lifecycle::{
            ChangeSetId, ChangeSetRecordV1, ChangeSetStatusV1, RootScopeV1,
            checked_change_set_id_v1, checked_selection_id_v1, committee_supports,
        },
        taira_activation::TAIRA_ACTIVATION_COMMITTEE_SIZE_V1,
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::collections::BTreeMap;

type Checked<T> = Result<T, u32>;
const LIMIT: usize = 64 << 20;

#[path = "runtime/boundary.rs"]
pub(super) mod boundary;
#[path = "runtime/historical.rs"]
pub(super) mod historical;

// ChangeSetId's JsonKeyCodec delegates to [u8; 32]. Decode both images
// as typed maps and compare the entire serialization with the original.
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct History {
    revert: BTreeMap<[u8; 32], Option<Original>>,
    blocks: BTreeMap<[u8; 32], ChangeSetRecordV1>,
}
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Original {
    value: ChangeSetRecordV1,
}
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Selection {
    #[norito(required)]
    revert: Option<PreviousSelection>,
    blocks: RootSelectionV1,
}
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct PreviousSelection {
    value: RootSelectionV1,
}

fn selection_id(s: &RootSelectionV1) -> Checked<SelectionId> {
    if !s.installed_storage.is_sorted_by(|a, b| a < b)
        || !s.active.is_sorted_by(|a, b| a < b)
        || !s.bindings.is_sorted_by(|a, b| a.wire_id < b.wire_id)
        || !s
            .restrictions
            .is_sorted_by(|a, b| a.definition < b.definition)
        || !s
            .completion_closures
            .is_sorted_by(|a, b| a.obligation < b.obligation)
        || s.completion_closures
            .iter()
            .any(|c| !c.definitions.is_sorted_by(|a, b| a < b))
    {
        return Err(1206);
    }
    checked_selection_id_v1(s).map_err(|_| 1207)
}

fn check_row(
    id: ChangeSetId,
    row: &ChangeSetRecordV1,
    height: u64,
    committee: &[PublicKey],
) -> Checked<()> {
    let change = &row.change_set;
    if change.network.as_bytes() != &TAIRA_NETWORK_ID_V1
        || change.root != RootScopeV1::Universal
        || change.qualification == [0; 32]
        || checked_change_set_id_v1(change).map_err(|_| 1208u32)? != id
    {
        return Err(1208);
    }
    let mut previous = None;
    for descriptor in &change.publish {
        let next = descriptor.id().map_err(|_| 1209u32)?;
        if previous.is_some_and(|prior| prior >= next) {
            return Err(1209);
        }
        previous = Some(next);
    }
    let start = change.effective_height;
    let end = row.support_window_end().ok_or(1210u32)?;
    // Core counts notice.blocks from proposal admission. The record only
    // identifies the approval height, which must precede the support window.
    if row.approved_height == 0
        || row.approved_height > height
        || row.approved_height >= start
        || row.proposed_ms > row.approved_ms
        || row.proposed_ms.checked_add(row.notice.ms).is_none()
        || row
            .approved_ms
            .checked_add(row.notice.approval_cushion_ms)
            .is_none()
    {
        return Err(1211);
    }
    match row.status {
        ChangeSetStatusV1::Scheduled if row.has_later_height(height) => {}
        ChangeSetStatusV1::Activated(h) | ChangeSetStatusV1::Lapsed(h)
            if h <= height && row.in_support_window(h) => {}
        ChangeSetStatusV1::Cancelled(h)
            if row.approved_height <= h && h <= height && row.has_later_height(h) => {}
        _ => return Err(1212),
    }
    if row.attestations.len() > committee.len()
        || !row
            .attestations
            .is_sorted_by(|a, b| a.attestation.validator < b.attestation.validator)
    {
        return Err(1213);
    }
    for signed in &row.attestations {
        let a = &signed.attestation;
        if !committee.contains(&a.validator)
            || a.network != change.network
            || a.root != change.root
            || a.predecessor != change.predecessor
            || a.successor != change.successor
            || a.tested_checkpoint == 0
            || a.tested_checkpoint > height
            // Activation and lapse use the support already committed at block start.
            || matches!(row.status, ChangeSetStatusV1::Activated(h) | ChangeSetStatusV1::Lapsed(h)
                if a.tested_checkpoint >= h)
            || matches!(row.status, ChangeSetStatusV1::Cancelled(h) if a.tested_checkpoint > h)
            || a.release == [0; 32]
            || !a.covers(id, start, end)
        {
            return Err(1214);
        }
        signed.verify().map_err(|_| 1215u32)?;
    }
    if let ChangeSetStatusV1::Activated(h) = row.status
        && !committee_supports(committee, &row.attestations, id, h)
    {
        return Err(1216);
    }
    Ok(())
}

// Activation and lapse occur at block start using the preceding support.
// No remaining transition can rewrite an approval, notice or frozen window.
fn check_update(old: &ChangeSetRecordV1, new: &ChangeSetRecordV1, height: u64) -> Checked<()> {
    if old == new {
        return Ok(());
    }
    if old.status != ChangeSetStatusV1::Scheduled
        || old.change_set != new.change_set
        || old.proposed_ms != new.proposed_ms
        || old.approved_ms != new.approved_ms
        || old.approved_height != new.approved_height
        || old.notice != new.notice
        || old.support_window_blocks != new.support_window_blocks
    {
        return Err(1217);
    }
    match new.status {
        ChangeSetStatusV1::Scheduled => {}
        ChangeSetStatusV1::Cancelled(h) if h == height => {}
        ChangeSetStatusV1::Activated(h) | ChangeSetStatusV1::Lapsed(h)
            if h == height && old.attestations == new.attestations =>
        {
            return Ok(());
        }
        _ => return Err(1218),
    }
    for prior in &old.attestations {
        let a = &prior.attestation;
        let retained = (a.valid_until, a.tested_checkpoint);
        if !new.attestations.iter().any(|entry| {
            let b = &entry.attestation;
            b.validator == a.validator && (b.valid_until, b.tested_checkpoint) >= retained
        }) {
            return Err(1219);
        }
    }
    Ok(())
}

// Check ID continuity only. Actual application requires Core and the
// complete published definition catalog, which this field does not own.
fn schedule<'a>(
    rows: impl Iterator<Item = (&'a [u8; 32], &'a ChangeSetRecordV1)>,
    selected: SelectionId,
) -> Checked<()> {
    let mut activated = BTreeMap::new();
    let mut scheduled = BTreeMap::new();
    for (id, record) in rows {
        let change = &record.change_set;
        let order = (change.effective_height, *id);
        match record.status {
            ChangeSetStatusV1::Activated(h) => {
                activated.insert((h, order), change);
            }
            ChangeSetStatusV1::Scheduled => {
                scheduled.insert(order, change);
            }
            _ => {}
        }
    }
    let mut cursor = selected;
    for change in activated.values().rev() {
        if change.successor != cursor {
            return Err(1220);
        }
        cursor = change.predecessor;
    }
    cursor = selected;
    for change in scheduled.values() {
        if change.predecessor != cursor {
            return Err(1221);
        }
        cursor = change.successor;
    }
    Ok(())
}

/// Accept only current-format records with byte-identical native readback.
pub(super) fn verify(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<()> {
    if height < 2
        || height == u64::MAX
        || committee.len() != TAIRA_ACTIVATION_COMMITTEE_SIZE_V1
        || committee
            .iter()
            .enumerate()
            .any(|(i, k)| committee[..i].contains(k))
    {
        return Err(1200);
    }
    for text in [raw, selection] {
        if text.is_empty() || text.len() > LIMIT {
            return Err(1201);
        }
        json::Parser::new(text)
            .preflight_document()
            .map_err(|_| 1201u32)?;
    }
    let table: History = json::from_str(raw).map_err(|_| 1202u32)?;
    if json::to_json_bounded(&table, LIMIT).map_err(|_| 1202u32)? != raw {
        return Err(1202);
    }
    let cell: Selection = json::from_str(selection).map_err(|_| 1205u32)?;
    if json::to_json_bounded(&cell, LIMIT).map_err(|_| 1205u32)? != selection {
        return Err(1205);
    }
    let current = selection_id(&cell.blocks)?;
    let previous = match &cell.revert {
        Some(undo) => selection_id(&undo.value)?,
        None => current,
    };
    if table.revert.keys().any(|k| !table.blocks.contains_key(k)) {
        return Err(1222); // No lifecycle deletion in this profile.
    }
    let mut activated = false;
    for (key, row) in &table.blocks {
        let id = ChangeSetId(*key);
        check_row(id, row, height, committee)?;
        if row.status == ChangeSetStatusV1::Activated(height) {
            activated = true;
        }
        match table.revert.get(key) {
            Some(Some(undo)) => {
                check_row(id, &undo.value, height - 1, committee)?;
                check_update(&undo.value, row, height)?;
            }
            Some(None) if row.approved_height == height => {}
            Some(None) => return Err(1223),
            None => {
                if row.approved_height == height
                    || matches!(row.status,
                    ChangeSetStatusV1::Activated(h) | ChangeSetStatusV1::Lapsed(h) |
                    ChangeSetStatusV1::Cancelled(h) if h == height)
                    || row
                        .attestations
                        .iter()
                        .any(|s| s.attestation.tested_checkpoint == height)
                {
                    return Err(1224);
                }
            }
        }
    }
    if !activated && current != previous {
        return Err(1225);
    }
    schedule(table.blocks.iter(), current)?;
    // Core writes the selection even if several changes end at the same ID.
    if activated && cell.revert.is_none() {
        return Err(1226);
    }
    let prior = table
        .blocks
        .iter()
        .filter_map(|(key, row)| match table.revert.get(key) {
            Some(None) => None,
            Some(Some(undo)) => Some((key, &undo.value)),
            None => Some((key, row)),
        });
    schedule(prior, previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::runtime::{
        definition::DefinitionId,
        lifecycle::{ChangeSetV1, RuntimeNoticeV1, SelectionTransitionV1, SupportAttestationV1},
    };
    use std::num::NonZeroU64;

    fn selected(n: u8) -> RootSelectionV1 {
        RootSelectionV1 {
            kernel: DefinitionId([n; 32]),
            commitment_profile: DefinitionId([2; 32]),
            services_profile: DefinitionId([3; 32]),
            installed_storage: Vec::new(),
            active: Vec::new(),
            bindings: Vec::new(),
            restrictions: Vec::new(),
            completion_closures: Vec::new(),
        }
    }

    fn keys() -> Vec<KeyPair> {
        let mut keys: Vec<_> = (11..=14)
            .map(|n| KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519))
            .collect();
        keys.sort_by(|a, b| a.public_key().cmp(b.public_key()));
        keys
    }

    fn committee() -> Vec<PublicKey> {
        keys().iter().map(|k| k.public_key().clone()).collect()
    }

    fn scheduled() -> ChangeSetRecordV1 {
        ChangeSetRecordV1 {
            change_set: ChangeSetV1 {
                network:
                    "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774"
                        .parse()
                        .unwrap(),
                root: RootScopeV1::Universal,
                predecessor: selected(1).id().unwrap(),
                successor: selected(4).id().unwrap(),
                effective_height: 20,
                publish: Vec::new(),
                transitions: vec![SelectionTransitionV1::SetKernel(DefinitionId([4; 32]))],
                qualification: [6; 32],
            },
            status: ChangeSetStatusV1::Scheduled,
            proposed_ms: 10,
            approved_height: 12,
            approved_ms: 20,
            notice: RuntimeNoticeV1 {
                blocks: 3,
                ms: 1,
                approval_cushion_ms: 2,
            },
            support_window_blocks: NonZeroU64::new(3).unwrap(),
            attestations: Vec::new(),
        }
    }

    fn supported() -> ChangeSetRecordV1 {
        let mut record = scheduled();
        let change = &record.change_set;
        record.attestations = keys()
            .iter()
            .map(|key| {
                SupportAttestationV1 {
                    network: change.network,
                    root: change.root,
                    change_set: change.id().unwrap(),
                    predecessor: change.predecessor,
                    successor: change.successor,
                    tested_checkpoint: 13,
                    valid_from: 19,
                    valid_until: 23,
                    release: [7; 32],
                    validator: key.public_key().clone(),
                }
                .sign(key.private_key())
                .unwrap()
            })
            .collect();
        record
    }

    fn cell() -> String {
        json::to_json(&Selection {
            revert: None,
            blocks: selected(1),
        })
        .unwrap()
    }

    fn encode(
        record: ChangeSetRecordV1,
        undo: impl IntoIterator<Item = Option<ChangeSetRecordV1>>,
    ) -> String {
        let key = record.change_set.id().unwrap().0;
        json::to_json(&History {
            revert: undo
                .into_iter()
                .map(|old| (key, old.map(|value| Original { value })))
                .collect(),
            blocks: BTreeMap::from([(key, record)]),
        })
        .unwrap()
    }

    #[test]
    fn accepts_empty_and_explicit_absent_predecessor() {
        let empty = r#"{"revert":{},"blocks":{}}"#;
        assert_eq!(verify(empty, &cell(), 12, &committee()), Ok(()));
        let raw = encode(scheduled(), Some(None));
        assert_eq!(verify(&raw, &cell(), 12, &committee()), Ok(()));
        assert_eq!(verify(&raw, &cell(), 13, &committee()), Err(1223));
        assert_eq!(
            verify(&encode(scheduled(), None), &cell(), 12, &committee()),
            Err(1224)
        );
        let mut duplicate = committee();
        duplicate[2] = duplicate[0].clone();
        assert_eq!(verify(empty, &cell(), 12, &duplicate), Err(1200));
    }

    #[test]
    fn approval_must_precede_activation_without_restarting_block_notice() {
        let mut record = scheduled();
        record.approved_height = 19;
        let raw = encode(record.clone(), Some(None));
        assert_eq!(verify(&raw, &cell(), 19, &committee()), Ok(()));
        record.approved_height = 20;
        let raw = encode(record, Some(None));
        assert_eq!(verify(&raw, &cell(), 20, &committee()), Err(1211));
    }

    #[test]
    fn support_can_be_renewed_until_the_block_start_decision() {
        let prior = supported();
        let mut updated = prior.clone();
        let mut statement = prior.attestations[0].attestation.clone();
        statement.release = [8; 32];
        let signer = &keys()[0];
        updated.attestations[0] = statement.clone().sign(signer.private_key()).unwrap();
        // Core accepts a new signed release with the same expiry and checkpoint.
        let check = |record| {
            let raw = encode(record, Some(Some(prior.clone())));
            verify(&raw, &cell(), 18, &committee())
        };
        assert_eq!(check(updated.clone()), Ok(()));
        statement.tested_checkpoint -= 1;
        updated.attestations[0] = statement.clone().sign(signer.private_key()).unwrap();
        assert_eq!(check(updated.clone()), Err(1219));
        statement.valid_until += 1;
        updated.attestations[0] = statement.sign(signer.private_key()).unwrap();
        assert_eq!(check(updated.clone()), Ok(()));
        updated.status = ChangeSetStatusV1::Lapsed(20);
        let raw = encode(updated, Some(Some(prior)));
        assert_eq!(verify(&raw, &cell(), 20, &committee()), Err(1218));
    }

    #[test]
    fn activated_requires_exact_support_and_bound_undo() {
        let prior = supported();
        let mut activated = prior.clone();
        activated.status = ChangeSetStatusV1::Activated(20);
        let selected_after = json::to_json(&Selection {
            revert: Some(PreviousSelection { value: selected(1) }),
            blocks: selected(4),
        })
        .unwrap();
        let raw = encode(activated.clone(), Some(Some(prior.clone())));
        assert_eq!(verify(&raw, &selected_after, 20, &committee()), Ok(()));
        assert_eq!(verify(&raw, &cell(), 20, &committee()), Err(1220));
        let no_undo = json::to_json(&Selection {
            revert: None,
            blocks: selected(4),
        })
        .unwrap();
        assert_eq!(verify(&raw, &no_undo, 20, &committee()), Err(1226));
        let mut changed = prior.clone();
        changed.notice.blocks += 1;
        assert_eq!(
            verify(
                &encode(activated.clone(), Some(Some(changed))),
                &selected_after,
                20,
                &committee()
            ),
            Err(1217)
        );
        activated.attestations.pop();
        assert_eq!(
            verify(
                &encode(activated, Some(Some(prior))),
                &selected_after,
                20,
                &committee()
            ),
            Err(1216)
        );
    }

    #[test]
    fn refuses_legacy_layouts_and_malformed_ids() {
        let raw = encode(supported(), None);
        let missing = raw.replace(r#""support_window_blocks":3,"#, "");
        assert_eq!(verify(&missing, &cell(), 18, &committee()), Err(1202));
        let legacy = raw.replacen(
            r#""attestation":{"#,
            r#""attestation":{"committee":"old","#,
            1,
        );
        assert_eq!(verify(&legacy, &cell(), 18, &committee()), Err(1202));
        let mut bad: History = json::from_str(&raw).unwrap();
        let (_, record) = bad.blocks.pop_first().unwrap();
        bad.blocks.insert([0; 32], record);
        assert_eq!(
            verify(&json::to_json(&bad).unwrap(), &cell(), 18, &committee()),
            Err(1208)
        );
        assert!(verify(&format!(" {raw}"), &cell(), 18, &committee()).is_err());
    }

    #[test]
    fn refuses_late_support_even_after_the_decision_height() {
        let mut record = supported();
        let id = record.change_set.id().unwrap();
        let mut support = record.attestations[0].attestation.clone();
        support.tested_checkpoint = 20;
        record.attestations[0] = support.sign(keys()[0].private_key()).unwrap();
        for status in [
            ChangeSetStatusV1::Activated(20),
            ChangeSetStatusV1::Lapsed(20),
            ChangeSetStatusV1::Cancelled(19),
        ] {
            record.status = status;
            assert_eq!(check_row(id, &record, 21, &committee()), Err(1214));
        }
    }

    #[test]
    fn rejects_expiry_overflow_bad_signatures_and_short_coverage() {
        let mut record = supported();
        let key = record.change_set.id().unwrap();
        assert_eq!(check_row(key, &record, 22, &committee()), Err(1212));
        record.support_window_blocks = NonZeroU64::new(4).unwrap();
        assert_eq!(check_row(key, &record, 18, &committee()), Err(1214));
        record.support_window_blocks = NonZeroU64::new(3).unwrap();
        record.attestations[0].attestation.release = [8; 32];
        assert_eq!(check_row(key, &record, 18, &committee()), Err(1215));
        let mut overflow = scheduled();
        overflow.change_set.effective_height = u64::MAX - 1;
        assert_eq!(
            check_row(
                overflow.change_set.id().unwrap(),
                &overflow,
                18,
                &committee()
            ),
            Err(1210)
        );
    }
}
