//! Archive-only inspection of the five committee-bound decisions on the
//! independently pinned historical donors. Preserve every committee-bound
//! signature with its original encoding. The one-shot activations can be
//! projected into a native journal only together with that evidence.
//! No archived signature can become an attestation for a new decision.
use super::{Checked, LIMIT, Selection, selection_id};
use iroha_crypto::{PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{DefinitionId, SelectionId},
        lifecycle::{
            ChangeSetId, ChangeSetStatusV1, ChangeSetV1, RootScopeV1, RuntimeNoticeV1,
            SUPPORT_ATTESTATION_DOMAIN, checked_change_set_id_v1, committee_digest,
        },
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use norito::{
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::collections::{BTreeMap, BTreeSet};

#[path = "historical/closed.rs"]
mod closed;

// SHA-256 of each complete retained snapshot.data, already recomputed by the
// native reader. The two images have the same sealed change-set history.
const CUTS: [(u64, &str); 2] = [
    (
        22_429,
        "e112b59ffd09e37c5b6b3adb8db67672dbf7f437d772292a02f3eebc06908a21",
    ),
    (
        22_436,
        "8e8b2b52ed9133cee76a90f5bb80015226a9c17cf53c0dc7fc5bc99ec1e38289",
    ),
];

// Original four-seat Parliament plan independently checked by the archive
// reader in scripts/taira_parliament_archive/rules.rs.
const PREDECESSOR: &str = "39ae412e4c8b40a167f0f8c8075c96d812f3c52295ef563733d0e818c5a18479";
const SUCCESSOR: &str = "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b";

// Schedule height, observed activation and canonical change identity from
// the five original four-signature certificates. The first predecessor is
// the separate SoraFS repair at 10,471. Neither the repair nor these five
// signatures can authorize a sixth change.
const REPAIRED: &str = "f4f73c1261d087963bdfdd045b09551e9dbefbc889b9e735b62f72d9e49e07bb";
const SCHEDULES: [(u64, u64, &str); 5] = [
    (
        12_754,
        12_794,
        "39dca694f521d14e4ddfd2ce278a7356c84ffee7da72493a79999dae23f8f91f",
    ),
    (
        17_136,
        17_149,
        "c959bb9acd2c103c5e3be4283fa4a2fedd5c743d9dd87ba92db521937ac15b99",
    ),
    (
        17_150,
        17_169,
        "3e7a390c0daa855e77a1f56e0809e09019d033efdd3721d1e729c74e8ca4feeb",
    ),
    (
        17_173,
        17_186,
        "af462945d26e3f37d1fbb4a80232ae34c13b1c6e734b02c701a93ab6e18590fb",
    ),
    (
        17_188,
        17_201,
        "82d7cfbc4386b41bbb1d00fdfa69943b011918212087656e35af22ecba44a3c3",
    ),
];

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct History {
    revert: BTreeMap<String, json::Value>,
    blocks: BTreeMap<[u8; 32], Record>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Record {
    change_set: ChangeSetV1,
    status: ChangeSetStatusV1,
    proposed_ms: u64,
    approved_height: u64,
    approved_ms: u64,
    notice: RuntimeNoticeV1,
    attestations: Vec<Signed>,
}

#[derive(JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
struct Signed {
    attestation: OriginalSupport,
    signature: Signature,
}

#[derive(norito::Encode, norito::NoritoSchema, JsonDeserialize, JsonSerialize)]
#[norito_schema(name = "iroha_data_model::runtime::lifecycle::SupportAttestationV1")]
#[norito(deny_unknown_fields)]
struct OriginalSupport {
    network: NetworkId,
    root: RootScopeV1,
    change_set: ChangeSetId,
    predecessor: SelectionId,
    successor: SelectionId,
    #[norito(json = "digest")]
    committee: [u8; 32],
    tested_checkpoint: u64,
    valid_from: u64,
    valid_until: u64,
    #[norito(json = "digest")]
    release: [u8; 32],
    validator: PublicKey,
}

mod digest {
    use norito::json::{self, BoundedJsonError, JsonWriteSink, Parser};
    pub(super) fn serialize(value: &[u8; 32], out: &mut String) {
        out.push('"');
        out.push_str(&hex::encode(value));
        out.push('"');
    }
    pub(super) fn serialize_bounded(
        value: &[u8; 32],
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        out.push('"')?;
        out.push_str(&hex::encode(value))?;
        out.push('"')
    }
    pub(super) fn deserialize(parser: &mut Parser<'_>) -> Result<[u8; 32], json::Error> {
        let mut bytes = [0; 32];
        let raw = parser.parse_string()?;
        hex::decode_to_slice(&raw, &mut bytes)
            .map_err(|_| json::Error::Message("expected a 32-byte digest".into()))?;
        // A byte-identical round trip below rejects alternate spellings.
        Ok(bytes)
    }
}

fn check_signatures(
    record: &Record,
    id: ChangeSetId,
    keys: &BTreeSet<&PublicKey>,
    digest: [u8; 32],
) -> Checked<()> {
    if record.attestations.len() != keys.len() {
        return Err(1235);
    }
    let change = &record.change_set;
    for (key, signed) in keys.iter().zip(&record.attestations) {
        let body = &signed.attestation;
        if &body.validator != *key
            || body.network != change.network
            || body.root != change.root
            || body.change_set != id
            || body.predecessor != change.predecessor
            || body.successor != change.successor
            || body.committee != digest
            || body.tested_checkpoint == 0
            || body.tested_checkpoint >= change.effective_height
            || body.valid_from != change.effective_height
            || change.effective_height.checked_add(1) != Some(body.valid_until)
            || body.release == [0; 32]
        {
            return Err(1235);
        }
        let frame = norito::encode_canonical_with_prefix(body, SUPPORT_ATTESTATION_DOMAIN)
            .map_err(|_| 1236u32)?;
        signed.signature.verify(key, &frame).map_err(|_| 1236u32)?;
    }
    Ok(())
}

struct Verified {
    by_activation: BTreeMap<u64, (ChangeSetId, Record)>,
    services: DefinitionId,
}

fn checked_history(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<Verified> {
    let keys: BTreeSet<_> = committee.iter().collect();
    if keys.len() != 4 || committee.len() != 4 {
        return Err(1231);
    }
    let digest = committee_digest(committee).map_err(|_| 1231u32)?;
    for input in [raw, selection] {
        if input.is_empty() || input.len() > LIMIT {
            return Err(1232);
        }
        json::Parser::new(input)
            .preflight_document()
            .map_err(|_| 1232u32)?;
    }
    let rows: History = json::from_str(raw).map_err(|_| 1232u32)?;
    let current: Selection = json::from_str(selection).map_err(|_| 1232u32)?;
    if !rows.revert.is_empty()
        || current.revert.is_some()
        || rows.blocks.len() != 5
        || json::to_json_bounded(&rows, LIMIT).map_err(|_| 1232u32)? != raw
        || json::to_json_bounded(&current, LIMIT).map_err(|_| 1232u32)? != selection
    {
        return Err(1233);
    }
    let mut order = BTreeMap::new();
    for (key, record) in rows.blocks {
        let id = ChangeSetId(key);
        let change = &record.change_set;
        let at = change.effective_height;
        if checked_change_set_id_v1(change).map_err(|_| 1234u32)? != id
            || change.network.as_bytes() != &TAIRA_NETWORK_ID_V1
            || change.root != RootScopeV1::Universal
            || change.qualification == [0; 32]
            || record.status != ChangeSetStatusV1::Activated(at)
            || at >= height
            || record.approved_height == 0
            || record.approved_height >= at
            || record.approved_ms < record.proposed_ms
            || record.proposed_ms.checked_add(record.notice.ms).is_none()
            || record
                .approved_ms
                .checked_add(record.notice.approval_cushion_ms)
                .is_none()
        {
            return Err(1234);
        }
        check_signatures(&record, id, &keys, digest)?;
        if order.insert(at, (id, record)).is_some() {
            return Err(1237);
        }
    }
    let mut cursor = selection_id(&current.blocks).map_err(|_| 1237u32)?;
    for (_, record) in order.values().rev() {
        let change = &record.change_set;
        if change.successor != cursor {
            return Err(1237);
        }
        cursor = change.predecessor;
    }
    Ok(Verified {
        by_activation: order,
        services: current.blocks.services_profile,
    })
}

fn pinned(
    raw: &str,
    selection: &str,
    height: u64,
    snapshot: [u8; 32],
    committee: &[PublicKey],
) -> Checked<Verified> {
    if !CUTS.contains(&(height, hex::encode(snapshot).as_str())) {
        return Err(1230);
    }
    verify_schedules(raw, selection, height, committee)
}

fn verify_schedules(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<Verified> {
    let history = checked_history(raw, selection, height, committee)?;
    for (approved, activated, expected) in SCHEDULES {
        let (id, record) = history.by_activation.get(&activated).ok_or(1238u32)?;
        if record.approved_height != approved || hex::encode(id.0) != expected {
            return Err(1238);
        }
    }
    let mut records = history.by_activation.values().map(|(_, r)| &r.change_set);
    let first = records.next().ok_or(1238u32)?;
    let terminal = records.next_back().ok_or(1238u32)?;
    if hex::encode(first.predecessor.0) != REPAIRED
        || terminal.effective_height != 17_201
        || hex::encode(terminal.predecessor.0) != PREDECESSOR
        || hex::encode(terminal.successor.0) != SUCCESSOR
        || terminal.publish.len() != 8
        || terminal.transitions.len() != 11
    {
        return Err(1238);
    }
    Ok(history)
}

/// A later source is acceptable for the one-time conversion only when its
/// separately authenticated snapshot retains both exact fields and the same
/// committee. Reconstruct from the signed original, never a supplied journal.
pub(in super::super) fn retained_journal(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<String> {
    if height < CUTS[1].0 {
        return Err(1260);
    }
    closed::check_fields(raw, selection, committee)?;
    let history = verify_schedules(raw, selection, height, committee)?;
    let original = closed::seal(raw, &history)?;
    Ok(original.journal)
}

pub(in super::super) fn verify(
    raw: &str,
    selection: &str,
    height: u64,
    snapshot: [u8; 32],
    committee: &[PublicKey],
) -> Checked<()> {
    pinned(raw, selection, height, snapshot, committee).map(drop)
}

/// Original donor storage, non-executable index and the terminal native
/// journal derived from them. These are inseparable during migration.
pub(in super::super) struct ClosedHistory<'a> {
    evidence: &'a str,
    index: String,
    commitment: [u8; 32],
    journal: String,
}

impl ClosedHistory<'_> {
    /// Current storage codec, closed rows only. Never use the journal by
    /// itself as support evidence or publish it as a checkpoint.
    pub(in super::super) fn journal(&self) -> &str {
        &self.journal
    }

    /// The exact storage bytes, including the original undo map and signatures.
    pub(in super::super) fn evidence(&self) -> &str {
        self.evidence
    }

    /// Canonical JSON facts in ascending activation order, with no State codec.
    pub(in super::super) fn index(&self) -> &str {
        &self.index
    }

    /// Number of consumed decisions in both representations. Undo is empty.
    pub(in super::super) fn len(&self) -> usize {
        SCHEDULES.len()
    }

    /// Domain-separated SHA-256 over the length-framed evidence and index.
    pub(in super::super) fn commitment(&self) -> [u8; 32] {
        self.commitment
    }
}

/// The caller authenticates the complete source snapshot before extracting
/// these fields. Only the cut with independently pinned field bytes is indexed.
pub(in super::super) fn project<'a>(
    raw: &'a str,
    selection: &str,
    height: u64,
    snapshot: [u8; 32],
    committee: &[PublicKey],
) -> Checked<ClosedHistory<'a>> {
    closed::check_source(raw, selection, height, snapshot, committee)?;
    let history = pinned(raw, selection, height, snapshot, committee)?;
    closed::seal(raw, &history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::runtime::{
        definition::{DefinitionId, RootSelectionV1},
        lifecycle::{SelectionTransitionV1, SupportAttestationV1},
    };

    fn selected(kernel: u8) -> RootSelectionV1 {
        RootSelectionV1 {
            kernel: DefinitionId([kernel; 32]),
            commitment_profile: DefinitionId([19; 32]),
            services_profile: DefinitionId([20; 32]),
            installed_storage: vec![],
            active: vec![],
            bindings: vec![],
            restrictions: vec![],
            completion_closures: vec![],
        }
    }

    // Synthetic keys, heights and descriptors exercise the parser and verifier
    // below the external source pins. They cannot meet the historical plan.
    fn fixture() -> (History, String, Vec<PublicKey>) {
        let mut signers: Vec<_> = (1..=4)
            .map(|n| KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519))
            .collect();
        signers.sort_by_key(|k| k.public_key().clone());
        let committee: Vec<_> = signers.iter().map(|k| k.public_key().clone()).collect();
        let digest = committee_digest(&committee).unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).unwrap(),
        ));
        let mut blocks = BTreeMap::new();
        for i in 1..=5 {
            let h = u64::from(i) * 10;
            let change_set = ChangeSetV1 {
                network,
                root: RootScopeV1::Universal,
                predecessor: selected(i).id().unwrap(),
                successor: selected(i + 1).id().unwrap(),
                effective_height: h,
                publish: Vec::new(),
                transitions: vec![SelectionTransitionV1::SetKernel(DefinitionId([i + 1; 32]))],
                qualification: [i; 32],
            };
            let id = change_set.id().unwrap();
            let attestations = signers
                .iter()
                .map(|key| {
                    let attestation = OriginalSupport {
                        network,
                        root: change_set.root,
                        change_set: id,
                        predecessor: change_set.predecessor,
                        successor: change_set.successor,
                        committee: digest,
                        tested_checkpoint: h - 2,
                        valid_from: h,
                        valid_until: h + 1,
                        release: [8; 32],
                        validator: key.public_key().clone(),
                    };
                    let bytes = norito::encode_canonical_with_prefix(
                        &attestation,
                        SUPPORT_ATTESTATION_DOMAIN,
                    )
                    .unwrap();
                    Signed {
                        attestation,
                        signature: Signature::try_new(key.private_key(), &bytes).unwrap(),
                    }
                })
                .collect();
            blocks.insert(
                id.0,
                Record {
                    change_set,
                    status: ChangeSetStatusV1::Activated(h),
                    proposed_ms: h,
                    approved_height: h - 3,
                    approved_ms: h + 1,
                    notice: RuntimeNoticeV1 {
                        blocks: 1,
                        ms: 1,
                        approval_cushion_ms: 1,
                    },
                    attestations,
                },
            );
        }
        let selection = Selection {
            revert: None,
            blocks: selected(6),
        };
        (
            History {
                revert: BTreeMap::new(),
                blocks,
            },
            json::to_json(&selection).unwrap(),
            committee,
        )
    }

    #[test]
    fn terminal_journal_retains_the_decisions_but_cannot_authorize_a_proposal() {
        let (rows, selection, committee) = fixture();
        let original = json::to_json(&rows).unwrap();
        let mut verified = checked_history(&original, &selection, 60, &committee).unwrap();
        let native = closed::terminal_journal(&verified).unwrap();
        let restored: super::super::History = json::from_str(&native).unwrap();
        assert_eq!(restored.blocks.len(), 5);
        assert!(restored.revert.is_empty());
        for (key, record) in &restored.blocks {
            let original = &rows.blocks[key];
            assert_eq!(record.change_set, original.change_set);
            assert_eq!(record.status, original.status);
            assert_eq!(record.approved_height, original.approved_height);
            assert_eq!(record.approved_ms, original.approved_ms);
            assert_eq!(record.proposed_ms, original.proposed_ms);
            assert_eq!(record.notice, original.notice);
            assert_eq!(record.support_window_blocks.get(), 1);
            assert!(record.attestations.is_empty());
        }
        assert_eq!(
            super::super::verify(&native, &selection, 60, &committee),
            Err(1216)
        );
        // An archived decision cannot serve as the draft for the next boundary.
        let consumed = &verified.by_activation[&50].1.change_set;
        assert_eq!(
            super::super::boundary::review(&native, consumed, 60),
            Err(1331)
        );
        assert_eq!(super::super::boundary::review("", consumed, 60), Err(1330));
        verified.by_activation.get_mut(&10).unwrap().1.status = ChangeSetStatusV1::Scheduled;
        assert_eq!(closed::terminal_journal(&verified), Err(1268));
        verified.by_activation.remove(&10);
        assert_eq!(closed::terminal_journal(&verified), Err(1268));
    }

    #[test]
    fn signed_predecessor_rows_do_not_become_current_records() {
        let (rows, selection, committee) = fixture();
        let raw = json::to_json(&rows).unwrap();
        let verified = checked_history(&raw, &selection, 60, &committee).unwrap();
        assert_eq!(
            verified.by_activation[&50].1.change_set.effective_height,
            50
        );
        assert!(super::super::verify(&raw, &selection, 60, &committee).is_err());
        assert_eq!(
            verify(&raw, &selection, 22_436, [0; 32], &committee),
            Err(1230)
        );
        for (height, pin) in CUTS {
            let pin = hex::decode(pin).unwrap().try_into().unwrap();
            assert_eq!(verify(&raw, &selection, height, pin, &committee), Err(1238));
        }
        assert!(
            checked_history(
                &raw.replace(
                    "\"attestations\":",
                    "\"support_window_blocks\":1,\"attestations\":"
                ),
                &selection,
                60,
                &committee
            )
            .is_err()
        );
        assert!(checked_history(&raw, &selection, 50, &committee).is_err());
        let mut other = committee.clone();
        other[0] = committee[1].clone();
        assert!(checked_history(&raw, &selection, 60, &other).is_err());
        let wrong = json::to_json(&Selection {
            revert: None,
            blocks: selected(3),
        })
        .unwrap();
        assert!(checked_history(&raw, &wrong, 60, &committee).is_err());
    }

    #[test]
    fn signed_committee_identity_and_original_frame_are_required() {
        let (mut rows, selection, committee) = fixture();
        let bad = |set: &History| {
            checked_history(&json::to_json(set).unwrap(), &selection, 60, &committee)
                .err()
                .unwrap()
        };
        rows.revert.insert("injected".to_owned(), json::Value::Null);
        assert_eq!(bad(&rows), 1233);
        rows.revert.clear();
        fn first(rows: &mut History) -> &mut Record {
            rows.blocks.values_mut().next().unwrap()
        }
        first(&mut rows).attestations.swap(0, 1);
        assert_eq!(bad(&rows), 1235);
        first(&mut rows).attestations.swap(0, 1);
        first(&mut rows).attestations[0].attestation.valid_until += 1;
        assert_eq!(bad(&rows), 1235);
        first(&mut rows).attestations[0].attestation.valid_until -= 1;
        first(&mut rows).attestations[0].attestation.valid_from -= 1;
        assert_eq!(bad(&rows), 1235);
        first(&mut rows).attestations[0].attestation.valid_from += 1;
        first(&mut rows).attestations[0].attestation.committee[0] ^= 1;
        assert_eq!(bad(&rows), 1235);
        first(&mut rows).attestations[0].attestation.committee[0] ^= 1;
        let a = &first(&mut rows).attestations[0].attestation;
        let current = SupportAttestationV1 {
            network: a.network,
            root: a.root,
            change_set: a.change_set,
            predecessor: a.predecessor,
            successor: a.successor,
            tested_checkpoint: a.tested_checkpoint,
            valid_from: a.valid_from,
            valid_until: a.valid_until,
            release: a.release,
            validator: a.validator.clone(),
        };
        let key = (1..=4)
            .map(|n| KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519))
            .find(|k| k.public_key() == &a.validator)
            .unwrap();
        first(&mut rows).attestations[0].signature =
            current.sign(key.private_key()).unwrap().signature;
        assert_eq!(bad(&rows), 1236);
        first(&mut rows).status = ChangeSetStatusV1::Scheduled;
        assert_eq!(bad(&rows), 1234);
    }
}
