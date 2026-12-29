//! A consumed-decision index for the isolated donor review. These facts do
//! not implement a State value, replay a change, or constitute a checkpoint.
//! The archive verifier owns finality and the original scheduling certificates.
//! Here the exact signed changes link those receipts to the historical support
//! in the pinned donor. The original signatures remain in the evidence only.
use super::{
    Checked, ClosedHistory, EARLIEST, REPAIRED, SCHEDULES, TAIRA_NETWORK_ID_V1, Verified,
    committee_digest,
};
use iroha_crypto::{Hash, PublicKey};
use iroha_data_model::runtime::{
    TRIGGER_LIFECYCLE_SERVICE_CLOSURE,
    definition::{DefinitionDescriptorV1, DefinitionId},
    lifecycle::{RuntimeNoticeV1, SelectionTransitionV1},
};
use norito::{derive::JsonSerialize, json};
use sha2::{Digest, Sha256};

const DOMAIN: &[u8] = b"iroha:taira:archive:consumed-activations:v1\0";
const MAX_EVIDENCE: usize = 4 << 20;
const MAX_INDEX: usize = 16 << 10;
const CHANGES: &str = "39122bbc32d1d90699835faecd40a9ac6fb181522829c7c84025842f8f5e130e";
const SELECTION: &str = "97690277494b92054ad964d6dc230d337e3f455fe4e0cdf000c453c42f533447";
const COMMITTEE: &str = "39efec28b12f80dcea51c060e268c834375258fe5dc1c404c8c4b0aa4a840327";
const SERVICES: &str = "233cb26adc22d4624ce7426c8f315884834b86c66de74a9ba91f5a7b31442fcb";

// External references, not additional approvals. The first receipt changed
// no services. Its resulting selection is the parent of the five decisions.
const REPAIR_RECEIPT: &str = "584a8f2673a7804a0e7da8384b1e1bc12a0d3beea001130c19c6bb33e0295fc3";
const REPAIR_PARENT: &str = "56c2328657d63a48e18c7d1bac5ae8f2406e6e71249a630ece7b504d0f9cd491";

// In SCHEDULES order, from the original block headers at the scheduling
// and activation heights and SHA-256 of the exact framed scheduling receipt.
// The caller must independently authenticate the archive against that cut.
struct Boundary {
    scheduled_ms: u64,
    activated_ms: u64,
    receipt: &'static str,
}

const BOUNDARIES: [Boundary; SCHEDULES.len()] = [
    Boundary {
        scheduled_ms: 1_794_620_354_361,
        activated_ms: 1_794_620_827_616,
        receipt: "3fd8c11b7aa4fbaca691cddb4df5a19806b0327acbc14d79a4d66cb4bc5af67b",
    },
    Boundary {
        scheduled_ms: 1_796_905_981_575,
        activated_ms: 1_796_906_015_485,
        receipt: "009915a7cebf6f975fea64594735aabaa32bbcf6dccc7c0aef06c2563d9d6972",
    },
    Boundary {
        scheduled_ms: 1_796_906_028_684,
        activated_ms: 1_796_906_123_565,
        receipt: "ad95d7a99b60d2f39a94a9d635ae17799c7e8d8fc804b32803746efe68e61429",
    },
    Boundary {
        scheduled_ms: 1_796_912_354_818,
        activated_ms: 1_796_912_414_310,
        receipt: "96594aaa8a73038f8008abedbc1924015669c6cd84d6600eb4d681731aa11b29",
    },
    Boundary {
        scheduled_ms: 1_796_912_460_811,
        activated_ms: 1_796_912_521_413,
        receipt: "16109553f98b3c66684380fbc737fbc145bea2fcf98bd5ddf4d473ae6d5a119a",
    },
];

fn digest(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.as_bytes()))
}

/// Accept a source only with the exact certified change-set and selection fields and the
/// original committee. No new activation may use this path.
pub(super) fn check_source(
    raw: &str,
    selection: &str,
    height: u64,
    committee: &[PublicKey],
) -> Checked<()> {
    if height < EARLIEST {
        return Err(1260);
    }
    // Check exact field bytes before allocating any donor-controlled vectors.
    if raw.len() > MAX_EVIDENCE
        || selection.len() > MAX_EVIDENCE
        || digest(raw) != CHANGES
        || digest(selection) != SELECTION
    {
        return Err(1261);
    }
    if committee.len() != 4
        || hex::encode(committee_digest(committee).map_err(|_| 1262u32)?) != COMMITTEE
    {
        return Err(1262);
    }
    Ok(())
}

// These five one-time schedules were proposed and approved in the same
// certified transaction. The predecessor ready() compared the block height
// for equality (Core change_set.rs before 5046773326). No support-window
// duration or eligibility outside that single block is inferred here.
fn check_clock(
    scheduled: u64,
    activated: u64,
    proposed_ms: u64,
    approved_ms: u64,
    notice: &RuntimeNoticeV1,
    boundary: &Boundary,
) -> Checked<()> {
    if scheduled >= activated
        || proposed_ms != boundary.scheduled_ms
        || approved_ms != boundary.scheduled_ms
        || scheduled
            .checked_add(notice.blocks)
            .is_none_or(|at| at > activated)
        || proposed_ms
            .checked_add(notice.ms)
            .is_none_or(|t| t > boundary.activated_ms)
        || approved_ms
            .checked_add(notice.approval_cushion_ms)
            .is_none_or(|t| t > boundary.activated_ms)
    {
        return Err(1263);
    }
    Ok(())
}

// Deliberately not ChangeSetRecordV1. There is no mutable status, executable
// change set, support window, signature, or State blocks/revert envelope.
#[derive(JsonSerialize)]
struct Consumed {
    consumed_id: String,
    predecessor: String,
    successor: String,
    scheduled_height: u64,
    scheduled_ms: u64,
    activated_height: u64,
    activated_ms: u64,
    source_row_sha256: String,
    scheduling_receipt_sha256: String,
}

#[derive(JsonSerialize)]
struct Trigger {
    activated_height: u64,
    consumed_id: String,
    profile: String,
    reference_closure: String,
}

#[derive(JsonSerialize)]
struct ArchiveIndex {
    schema: String,
    network: String,
    source_height: u64,
    source_snapshot_sha256: String,
    source_selection_sha256: String,
    evidence_sha256: String,
    original_committee_digest: String,
    undo_rows: usize,
    preceding_repair_height: u64,
    preceding_repair_parent: String,
    preceding_repair_successor: String,
    preceding_repair_receipt_sha256: String,
    consumed: Vec<Consumed>,
    trigger_lifecycle: Trigger,
}

fn trigger_profile(changes: &Verified) -> Checked<Trigger> {
    // Recompute the original service identity from the signed publication,
    // never from a later host's service defaults or its baseline selection.
    let expected = changes.services;
    let mut selected = changes.by_activation.iter().flat_map(|(at, (id, row))| {
        row.change_set.transitions.iter().filter_map(move |step| {
            if let SelectionTransitionV1::SetServicesProfile(profile) = step {
                Some((*at, *id, *profile, row))
            } else {
                None
            }
        })
    });
    let (height, id, profile, row) = selected.next().ok_or(1264u32)?;
    if selected.next().is_some()
        || height != SCHEDULES[0].1
        || profile != expected
        || hex::encode(profile.0) != SERVICES
    {
        return Err(1264);
    }
    let closure = trigger_closure(&row.change_set.publish, profile)?;
    Ok(Trigger {
        activated_height: height,
        consumed_id: hex::encode(id.0),
        profile: hex::encode(profile.0),
        reference_closure: hex::encode(closure),
    })
}

fn trigger_closure(
    publications: &[DefinitionDescriptorV1],
    profile: DefinitionId,
) -> Checked<[u8; 32]> {
    let mut profiles = publications.iter().filter_map(|d| match d {
        DefinitionDescriptorV1::ServicesProfile(p) => Some((d, p)),
        _ => None,
    });
    let (definition, selected) = profiles.next().ok_or(1265u32)?;
    if profiles.next().is_some()
        || definition.id().map_err(|_| 1265u32)? != profile
        || !selected.services.is_sorted_by(|a, b| a.name < b.name)
    {
        return Err(1265);
    }
    let closure: [u8; 32] = Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into();
    if !selected
        .services
        .iter()
        .any(|s| s.name == "trigger_lifecycle" && s.reference_closure == closure)
    {
        return Err(1265);
    }
    Ok(closure)
}

fn commitment(evidence: &str, index: &str) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    for raw in [evidence, index] {
        hash.update((raw.len() as u64).to_le_bytes());
        hash.update(raw.as_bytes());
    }
    hash.finalize().into()
}

// All five transactions were one-shot changes. Core before 5046773326
// compared the effective and actual heights for equality. Each of the
// twenty signatures independently covers exactly [height, height + 1).
// A live support receipt has a DIFFERENT message. Keep the signed originals
// in ClosedHistory and never populate a mutable support slot from them.
pub(super) fn terminal_journal(verified: &Verified) -> Checked<String> {
    use super::super::{History, schedule};
    use iroha_data_model::runtime::lifecycle::{ChangeSetRecordV1, ChangeSetStatusV1};
    use std::{collections::BTreeMap, num::NonZeroU64};

    let mut blocks = BTreeMap::new();
    for (&at, (id, old)) in &verified.by_activation {
        if old.status != ChangeSetStatusV1::Activated(at)
            || old.change_set.effective_height != at
            || old.attestations.len() != 4
            || old.attestations.iter().any(|s| {
                s.attestation.valid_from != at
                    || at.checked_add(1) != Some(s.attestation.valid_until)
            })
        {
            return Err(1268);
        }
        let decision = ChangeSetRecordV1 {
            change_set: old.change_set.clone(),
            status: ChangeSetStatusV1::Activated(at),
            proposed_ms: old.proposed_ms,
            approved_height: old.approved_height,
            approved_ms: old.approved_ms,
            notice: old.notice,
            support_window_blocks: NonZeroU64::MIN,
            attestations: Vec::new(),
        };
        if !decision.in_support_window(at)
            || decision.has_later_height(at)
            || blocks.insert(id.0, decision).is_some()
        {
            return Err(1268);
        }
    }
    if blocks.len() != SCHEDULES.len() {
        return Err(1268);
    }
    let journal = History {
        revert: BTreeMap::new(),
        blocks,
    };
    let bytes = json::to_json_bounded(&journal, MAX_EVIDENCE).map_err(|_| 1269u32)?;
    let restored: History = json::from_str(&bytes).map_err(|_| 1269u32)?;
    if !restored.revert.is_empty() || restored.blocks != journal.blocks {
        return Err(1269);
    }
    let (_, (_, last)) = verified.by_activation.last_key_value().ok_or(1269u32)?;
    schedule(restored.blocks.iter(), last.change_set.successor)?;
    Ok(bytes)
}

/// The terminal native journal alone, after the same clock checks as [`seal`].
pub(super) fn journal(history: &Verified) -> Checked<String> {
    consumed(history)?;
    terminal_journal(history)
}

fn consumed(history: &Verified) -> Checked<Vec<Consumed>> {
    let mut consumed = Vec::with_capacity(SCHEDULES.len());
    for ((scheduled, activated, _), boundary) in SCHEDULES.into_iter().zip(&BOUNDARIES) {
        let (id, row) = history.by_activation.get(&activated).ok_or(1266u32)?;
        check_clock(
            scheduled,
            activated,
            row.proposed_ms,
            row.approved_ms,
            &row.notice,
            boundary,
        )?;
        let bytes = json::to_json_bounded(row, MAX_EVIDENCE).map_err(|_| 1266u32)?;
        consumed.push(Consumed {
            consumed_id: hex::encode(id.0),
            predecessor: hex::encode(row.change_set.predecessor.0),
            successor: hex::encode(row.change_set.successor.0),
            scheduled_height: scheduled,
            scheduled_ms: boundary.scheduled_ms,
            activated_height: activated,
            activated_ms: boundary.activated_ms,
            source_row_sha256: digest(&bytes),
            scheduling_receipt_sha256: boundary.receipt.into(),
        });
    }
    Ok(consumed)
}

pub(super) fn seal<'a>(
    raw: &'a str,
    history: &Verified,
    height: u64,
    snapshot: [u8; 32],
) -> Checked<ClosedHistory<'a>> {
    let index = ArchiveIndex {
        schema: "iroha.taira.archive.consumed_activations.v1".into(),
        network: hex::encode(TAIRA_NETWORK_ID_V1),
        source_height: height,
        source_snapshot_sha256: hex::encode(snapshot),
        source_selection_sha256: SELECTION.into(),
        evidence_sha256: digest(raw),
        original_committee_digest: COMMITTEE.into(),
        undo_rows: 0,
        preceding_repair_height: 10_471,
        preceding_repair_parent: REPAIR_PARENT.into(),
        preceding_repair_successor: REPAIRED.into(),
        preceding_repair_receipt_sha256: REPAIR_RECEIPT.into(),
        consumed: consumed(history)?,
        trigger_lifecycle: trigger_profile(history)?,
    };
    let index = json::to_json_bounded(&index, MAX_INDEX).map_err(|_| 1267u32)?;
    Ok(ClosedHistory {
        evidence: raw,
        commitment: commitment(raw, &index),
        journal: terminal_journal(history)?,
        index,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::{
        definition::{ServiceEntryV1, ServicesProfileDescriptorV1},
        lifecycle::ChangeSetRecordV1,
    };

    #[test]
    fn only_the_exact_certified_fields_can_be_indexed_at_any_later_cut() {
        for (height, expected) in [
            (EARLIEST - 1, 1260),
            (EARLIEST, 1261),
            (EARLIEST + 72, 1261),
            (u64::MAX, 1261),
        ] {
            let result = super::super::project("{}", "{}", height, [7; 32], &[]);
            assert_eq!(
                super::super::retained_journal("{}", "{}", height, &[]),
                Err(expected)
            );
            assert_eq!(result.err(), Some(expected));
            assert_eq!(check_source("{}", "{}", height, &[]), Err(expected));
        }
    }

    #[test]
    fn approved_and_activated_clocks_cannot_be_shifted_or_overflow() {
        let mut previous = 0;
        for ((scheduled, activated, _), clock) in SCHEDULES.into_iter().zip(&BOUNDARIES) {
            assert!(previous < clock.scheduled_ms);
            previous = clock.activated_ms;
            let ms = clock.scheduled_ms;
            let elapsed = clock.activated_ms - ms;
            let mut notice = RuntimeNoticeV1 {
                blocks: activated - scheduled,
                ms: elapsed,
                approval_cushion_ms: elapsed,
            };
            let check = |n: &RuntimeNoticeV1| check_clock(scheduled, activated, ms, ms, n, clock);
            assert_eq!(check(&notice), Ok(()));
            assert_eq!(
                check_clock(scheduled, activated, ms, ms + 1, &notice, clock),
                Err(1263)
            );
            assert_eq!(
                check_clock(scheduled, activated, ms - 1, ms, &notice, clock),
                Err(1263)
            );
            notice.blocks += 1;
            assert_eq!(check(&notice), Err(1263));
            notice.blocks = 1;
            notice.ms += 1;
            assert_eq!(check(&notice), Err(1263));
            notice.ms = 0;
            notice.approval_cushion_ms = u64::MAX;
            assert_eq!(check(&notice), Err(1263));
        }
    }

    #[test]
    fn historical_trigger_needs_the_exact_published_closure() {
        let expected: [u8; 32] = Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into();
        let descriptor = |reference_closure| {
            DefinitionDescriptorV1::ServicesProfile(ServicesProfileDescriptorV1 {
                services: vec![ServiceEntryV1 {
                    name: "trigger_lifecycle".into(),
                    reference_closure,
                }],
            })
        };
        let profile = descriptor(expected);
        let id = profile.id().unwrap();
        assert_eq!(
            trigger_closure(std::slice::from_ref(&profile), id),
            Ok(expected)
        );
        assert_eq!(trigger_closure(&[], id), Err(1265));
        let changed = descriptor([9; 32]);
        assert_eq!(
            trigger_closure(std::slice::from_ref(&changed), id),
            Err(1265)
        );
        assert_eq!(
            trigger_closure(std::slice::from_ref(&changed), changed.id().unwrap()),
            Err(1265)
        );
        assert_eq!(trigger_closure(&[profile, changed], id), Err(1265));
    }

    #[test]
    fn consumed_facts_cannot_parse_as_a_live_row_or_current_storage() {
        let entry = Consumed {
            consumed_id: SCHEDULES[0].2.into(),
            predecessor: REPAIRED.into(),
            successor: "test".into(),
            scheduled_height: SCHEDULES[0].0,
            scheduled_ms: BOUNDARIES[0].scheduled_ms,
            activated_height: SCHEDULES[0].1,
            activated_ms: BOUNDARIES[0].activated_ms,
            source_row_sha256: digest("test"),
            scheduling_receipt_sha256: BOUNDARIES[0].receipt.into(),
        };
        let encoded = json::to_json_bounded(&entry, MAX_INDEX).unwrap();
        assert!(json::from_str::<ChangeSetRecordV1>(&encoded).is_err());
        assert!(json::from_str::<super::super::super::History>(&encoded).is_err());
        for field in [
            "change_set",
            "status",
            "attestations",
            "support_window_blocks",
        ] {
            assert!(!encoded.contains(field));
        }
    }

    #[test]
    fn archive_commitment_binds_both_exact_images_and_their_boundary() {
        let pin = commitment("ab", "c");
        assert_eq!(
            hex::encode(pin),
            "ec73fcfcc857a78d61a569585e19ca803cf7a1a686077e41a0c2790927eafa5b"
        );
        let archive = ClosedHistory {
            evidence: "ab",
            index: "c".into(),
            journal: "journal".into(),
            commitment: pin,
        };
        assert_eq!(archive.len(), 5);
        assert_eq!(archive.journal(), "journal");
        assert_eq!(
            archive.commitment(),
            commitment(archive.evidence(), archive.index())
        );
        assert_ne!(pin, commitment("a", "bc"));
        assert_ne!(pin, commitment("ab ", "c"));
        assert_ne!(pin, commitment("ab", "c "));
    }
}
