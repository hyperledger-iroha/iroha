//! The registrations are real signed Taira genesis fields. The enclosing
//! generation is constructed for the codec test, never a donor State claim.

use super::super::{Facts, delta};
use super::*;
use iroha_data_model::{
    account::AccountController,
    sccp::{
        generation::{SccpCommitteeGenerationV1, SccpGenerationCauseV1, SccpGenerationEndV1},
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
    },
    sumeragi_finality::{SumeragiFinalityProof, certified_result::committee_root},
};
use norito::codec::{DecodeAll as _, Encode as _};

fn origin() -> TairaOriginV1 {
    let bytes = crate::archive_fixture::proof(1);
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .unwrap();
    TairaOriginV1::authenticate(&proof).unwrap()
}

fn fixture(origin: &TairaOriginV1) -> (SccpCommitteeGenerationV1, [&[u8]; 4]) {
    let mut keys: Vec<[u8; 48]> = origin
        .validators()
        .iter()
        .map(|v| v.public_key.borrowed_parts().unwrap().1.try_into().unwrap())
        .collect();
    keys.sort_unstable();
    let root = committee_root(&keys).unwrap();
    let owners =
        [70938usize, 68316, 70064, 69190].map(|start| &origin.proposal()[start..start + 79]);
    let members = owners
        .iter()
        .enumerate()
        .map(|(i, owner)| {
            let controller = AccountController::decode_all(&mut &**owner).unwrap();
            assert_eq!(controller.encode(), *owner);
            Some(SccpGenerationMemberV1 {
                lane_id: LaneId::SINGLE,
                validator: controller.account_id().unwrap(),
                activation_height: i as u64 + 1,
            })
        })
        .collect();
    let grace = SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1;
    let record = SccpCommitteeGenerationV1 {
        generation: 2,
        committee_root: root,
        keys,
        members,
        cause: SccpGenerationCauseV1::Heartbeat,
        start_height: 5,
        start_timestamp_ms: 101,
        start_lc: 100,
        validity_ms: 10,
        deadline_ms: 111,
        grace_ms: grace,
        progress_cap_ms: 10,
        liable_until_lc: 110 + grace,
        dest_cleared_lc: Some(130),
        end: Some(SccpGenerationEndV1 {
            end_height: 10,
            end_timestamp_ms: 120,
            next_committee_root: root,
            successor_validity_ms: 10,
        }),
    };
    assert!(record.is_well_formed());
    (record, owners)
}

fn push(out: &mut Vec<u8>, field: &[u8]) {
    wire::write_len_to_vec(out, field.len() as u64);
    out.extend_from_slice(field);
}

// Replace only member owners with the exact signed registration bytes.
fn original(record: &SccpCommitteeGenerationV1, owners: [&[u8]; 4]) -> Vec<u8> {
    let _flags = wire::DecodeFlagsGuard::enter(wire::default_encode_flags());
    let bytes = record.encode();
    let mut rest = bytes.as_slice();
    for _ in 0..3 {
        take(&mut rest).unwrap();
    }
    let mut out = bytes[..bytes.len() - rest.len()].to_vec();
    take(&mut rest).unwrap();
    let mut rows = 4u64.to_le_bytes().to_vec();
    for (member, owner) in record.members.iter().zip(owners) {
        if let Some(member) = member {
            let mut row = Vec::new();
            push(&mut row, &member.lane_id.encode());
            push(&mut row, owner);
            push(&mut row, &member.activation_height.encode());
            let mut present = vec![1];
            push(&mut present, &row);
            push(&mut rows, &present);
        } else {
            push(&mut rows, &[0]);
        }
    }
    push(&mut out, &rows);
    out.extend_from_slice(rest);
    out
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn signed_taira_owners_preserve_exact_slots_lifecycle_and_original_pool() {
    let origin = origin();
    let (mut record, owners) = fixture(&origin);
    let budget = AllocationBudget::new(1 << 20);
    for unresolved in [false, true] {
        if unresolved {
            record.members[1] = None;
        }
        let source = original(&record, owners);
        let retained = generation(&origin, &source, &budget).unwrap();
        assert!(retained.belongs_to(&budget));
        assert_eq!(retained.encode(), record.encode());
        assert_eq!(source, original(&record, owners));
        drop(retained);
        assert_eq!(budget.reserved_bytes(), 0);
        assert!(RetainedSccpGeneration::decode_canonical(&source, &budget).is_err());
        assert!(generation(&origin, &record.encode(), &budget).is_err());
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn taira_rejects_foreign_mixed_or_reordered_generation_members_and_signing_keys() {
    let origin = origin();
    let (mut record, owners) = fixture(&origin);
    let budget = AllocationBudget::new(1 << 20);
    let reject = |bytes: &[u8]| {
        assert!(generation(&origin, bytes, &budget).is_err());
        assert_eq!(budget.reserved_bytes(), 0);
    };
    let mut swapped = owners;
    swapped.swap(1, 3);
    reject(&original(&record, swapped));
    let mut mixed = owners;
    let current = record.members[1].as_ref().unwrap().validator.encode();
    mixed[1] = &current;
    reject(&original(&record, mixed));
    let mut foreign = owners;
    let mut changed = owners[2].to_vec();
    changed[50] ^= 1;
    foreign[2] = &changed;
    reject(&original(&record, foreign));
    let mut truncated = original(&record, owners);
    truncated.pop();
    reject(&truncated);
    let mut trailing = original(&record, owners);
    trailing.push(0);
    reject(&trailing);
    record.members[0].as_mut().unwrap().lane_id = LaneId::new(5);
    reject(&original(&record, owners));
    record.members[0].as_mut().unwrap().lane_id = LaneId::SINGLE;
    record.members[0].as_mut().unwrap().activation_height = record.start_height + 1;
    reject(&original(&record, owners));
    record.members[0].as_mut().unwrap().activation_height = 1;
    let foreign_key =
        iroha_crypto::KeyPair::try_from_seed(vec![42; 32], Algorithm::BlsNormal).unwrap();
    record.keys[0] = foreign_key
        .public_key()
        .borrowed_parts()
        .unwrap()
        .1
        .try_into()
        .unwrap();
    record.keys.sort_unstable();
    record.committee_root = committee_root(&record.keys).unwrap();
    assert!(record.is_well_formed());
    reject(&original(&record, owners));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn taira_fact_retry_is_atomic_and_distinct_from_current_application() {
    let origin = origin();
    let (record, owners) = fixture(&origin);
    let raw = original(&record, owners);
    let current = record.encode();
    let budget = AllocationBudget::new(1 << 22);
    let mut facts = Facts::new(&budget).unwrap();
    let key = record.generation.encode();
    let entry = delta::Entry {
        name: b"sccp_committee_generations",
        key: Some(&key),
        value: Some(&raw),
    };
    let held = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    assert!(matches!(
        facts.apply_taira(entry, &budget, &origin),
        Err(Error::Preparation(Preparation::Admission(_)))
    ));
    drop(held);
    assert!(facts.generations.view().get(&record.generation).is_none());
    assert!(facts.apply(entry, &budget).is_err());
    let native = delta::Entry {
        value: Some(&current),
        ..entry
    };
    assert!(facts.apply_taira(native, &budget, &origin).is_err());
    assert!(
        facts
            .apply_taira(
                delta::Entry {
                    key: Some(&3u64.encode()),
                    ..entry
                },
                &budget,
                &origin
            )
            .is_err()
    );
    facts.apply_taira(entry, &budget, &origin).unwrap();
    assert_eq!(
        facts
            .generations
            .view()
            .get(&record.generation)
            .unwrap()
            .encode(),
        current
    );
    facts
        .apply_taira(
            delta::Entry {
                value: None,
                ..entry
            },
            &budget,
            &origin,
        )
        .unwrap();
    assert!(facts.generations.view().get(&record.generation).is_none());
    facts.apply(native, &budget).unwrap();
    assert_eq!(
        facts
            .generations
            .view()
            .get(&record.generation)
            .unwrap()
            .encode(),
        current
    );
    assert!(
        facts
            .apply_taira(
                delta::Entry {
                    name: b"sccp_forgery_offences",
                    ..entry
                },
                &budget,
                &origin
            )
            .is_err()
    );
    drop(facts);
    assert_eq!(budget.reserved_bytes(), 0);
}
