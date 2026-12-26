//! DATA-only L3 gates; no fixture record authenticates a forgery or grants execution.

use super::*;
use crate::smartcontracts::isi::sccp::committee_storage::CommitteeFixtureStorage as _;
use crate::state::scalar_cell_custody::ScalarCellFixtureBlock as _;
use crate::{
    smartcontracts::isi::sccp::test_support::{
        authority, publish_fixture_evidence, remove_fixture_evidence, sample_generation_at,
    },
    state::World,
};
use iroha_data_model::sccp::generation::{
    SccpCommitteeGenerationV1, SccpGenerationEndV1, SccpGenerationMemberV1,
};
use iroha_data_model::{
    nexus::PublicLaneValidatorStatus, sumeragi_finality::certified_result::SccpFinalityHeaderV1,
};
use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::Quantity;

// Mutate fixture scalar cells through their actual MV writer/publication API.
fn set_cell(cell: &mv::cell::Cell<u64, iroha_allocation::AllocationCharge>, value: u64) {
    let mut block = cell.block();
    *block.get_mut() = value;
    block.commit();
    assert_eq!(*cell.view().get(), value);
}

fn validator() -> PublicLaneValidatorRecord {
    let account = authority(0x71);
    PublicLaneValidatorRecord {
        lane_id: LaneId::SINGLE,
        validator: account.clone(),
        peer_id: PeerId::new(crate::smartcontracts::isi::sccp::test_support::authority_key(0x71)),
        stake_account: account,
        total_stake: Quantity::zero(),
        self_stake: Quantity::zero(),
        metadata: Metadata::default(),
        status: PublicLaneValidatorStatus::Exited,
        activation_height: 1,
        election_exit_height: Some(2),
        deactivation_height: Some(2),
    }
}

fn generation(v: &PublicLaneValidatorRecord) -> SccpCommitteeGenerationV1 {
    let mut g = sample_generation_at(7, 2);
    g.members[0] = Some(SccpGenerationMemberV1 {
        lane_id: v.lane_id,
        validator: v.validator.clone(),
        activation_height: v.activation_height,
    });
    g.end = Some(SccpGenerationEndV1 {
        end_height: 2,
        end_timestamp_ms: g.start_timestamp_ms + 1,
        successor_validity_ms: g.validity_ms,
        next_committee_root: g.committee_root,
    });
    assert!(g.is_well_formed());
    g
}

fn worlds(g: &SccpCommitteeGenerationV1) -> (World, World) {
    let mut parent = World::new();
    parent
        .sccp_committee_generations
        .insert(g.generation, g.clone());
    set_cell(&parent.sccp_committee_current, 8);
    (parent, World::new())
}

fn check(
    parent: &World,
    current: &World,
    validator: &PublicLaneValidatorRecord,
    through: Option<u64>,
) -> Result<Option<ReleaseBlocker>, ForgeryStorageError> {
    let pending = through.map(|end| request(validator.activation_height, end));
    check_request(parent, current, validator, pending.as_ref())
}

fn request(first: u64, end: u64) -> PublicLaneUnbonding {
    PublicLaneUnbonding {
        request_id: Hash::new(b"retained SCCP liability"),
        amount: Quantity::one(),
        lots: [(first, Quantity::one())].into(),
        release_at_ms: 0,
        slashable_through_height: end,
        liability_release_height: end + 10,
    }
}

fn check_request(
    parent: &World,
    current: &World,
    validator: &PublicLaneValidatorRecord,
    pending: Option<&PublicLaneUnbonding>,
) -> Result<Option<ReleaseBlocker>, ForgeryStorageError> {
    release_blocker(
        crate::smartcontracts::isi::sccp::eligibility::Current(&parent.view()),
        &current.view(),
        validator,
        pending,
        current.sccp_forgery_offences.allocation_budget(),
    )
}

fn insert_pending_claim(
    world: &mut World,
    v: &PublicLaneValidatorRecord,
    generation: &SccpCommitteeGenerationV1,
) -> Hash {
    use crate::sumeragi::evidence::record::{parse_record, sccp_storage_claim_for_testing};
    let mut data = sccp_storage_claim_for_testing();
    let RecordedEvidenceV1::SccpForgery(forgery) = &mut data.evidence else {
        unreachable!()
    };
    forgery.generation = generation.generation;
    forgery.start_height = generation.start_height;
    forgery.offenders[0].lane_id = v.lane_id;
    forgery.offenders[0].validator = v.validator.clone();
    forgery.offenders[0].activation_height = v.activation_height;
    let mut fields = SccpFinalityHeaderV1::parse(&forgery.evidence.header)
        .unwrap()
        .fields();
    fields.committee_root = generation.committee_root;
    fields.generation = generation.generation;
    forgery.evidence.header = *SccpFinalityHeaderV1::from_fields(&fields)
        .unwrap()
        .as_bytes();
    data.attribution.scope = EvidenceScope::SccpGeneration {
        generation: generation.generation,
    };
    data.attribution.authority_generation = generation.committee_root;
    data.attribution.height = generation.start_height;
    let budget = world.sccp_forgery_offences.allocation_budget();
    let encoded = norito::json::to_json(&data).unwrap();
    let record = parse_record(&mut norito::json::Parser::new(&encoded), budget).unwrap();
    let id = record.sccp_evidence_id().unwrap();
    let key = OffenceKey::try_copy(generation.generation, v.lane_id, &v.validator, budget).unwrap();
    world
        .sccp_forgery_offences
        .try_with_admitted_block(|block| {
            block
                .try_insert_admitted(key, id)
                .map_err(|(_, error)| error)
        })
        .unwrap();
    let id = Hash::prehashed(id);
    publish_fixture_evidence(world, id, record);
    id
}

/// Retained DATA for a pending first-generation offence against fixture member 50.
/// The enclosing transaction sets the maximum and installs the original generation.
pub(in crate::smartcontracts::isi::sccp) fn first_generation_claim(
    world: &mut World,
) -> (Hash, SccpCommitteeGenerationV1) {
    let mut v = validator();
    v.validator = authority(50);
    let mut g = sample_generation_at(1, 1);
    for (i, slot) in g.members.iter_mut().enumerate() {
        *slot = Some(SccpGenerationMemberV1 {
            lane_id: v.lane_id,
            validator: authority(50 + u8::try_from(i).unwrap()),
            activation_height: v.activation_height,
        });
    }
    g.end = Some(SccpGenerationEndV1 {
        end_height: 1,
        end_timestamp_ms: g.start_timestamp_ms + 1,
        successor_validity_ms: g.validity_ms,
        next_committee_root: g.committee_root,
    });
    assert!(g.is_well_formed());
    (insert_pending_claim(world, &v, &g), g)
}

#[test]
fn pending_cut_tracks_latest_overlapping_claim_and_original_activation() {
    use crate::smartcontracts::isi::sccp::test_support::{blank_state, header, install_generation};
    let mut state = blank_state();
    let (_, first) = first_generation_claim(&mut state.world);
    let mut second = sample_generation_at(2, 2);
    second.members = first.members.clone();
    let mut v = validator();
    v.validator = authority(50);
    let id = insert_pending_claim(&mut state.world, &v, &second);
    let mut block = state.block(header(4));
    let mut stx = block.transaction();
    install_generation(&mut stx, 1, &first).unwrap();
    install_generation(&mut stx, 2, &second).unwrap();
    store::raise_forgery_max_generation(&mut stx, 2);
    let mut members = first.members.clone();
    members.swap(0, 3);
    fn price(
        world: &(impl WorldReadOnly + ?Sized),
        members: &[Option<SccpGenerationMemberV1>],
    ) -> [u64; 31] {
        prior_pending_cuts(world, 3, members, || Ok(()), || "invalid").unwrap()
    }
    assert_eq!(&price(&*stx.world, &members)[..4], &[0, 0, 0, 2]);
    let mut record = stx.world.consensus_evidence.get(&id).unwrap().clone();
    record.penalty_status = EvidencePenaltyStatus::Applied { height: 4 };
    stx.world
        .consensus_evidence
        .try_insert_admitted(id, record)
        .expect("admit the applied penalty")
        .expect("the pending penalty exists");
    assert_eq!(&price(&*stx.world, &members)[..4], &[0, 0, 0, 1]);
    members[3].as_mut().unwrap().activation_height = 3;
    assert_eq!(&price(&*stx.world, &members)[..4], &[0, 0, 0, 0]);
    assert_eq!(
        prior_pending_cuts(&*stx.world, 3, &members, || Err("deadline"), || "invalid"),
        Err("deadline")
    );
}

#[test]
fn liability_is_inclusive_at_h_and_clock_and_matches_captured_registration() {
    let v = validator();
    let g = generation(&v);
    let (parent, current) = worlds(&g);
    set_cell(
        &current.sccp_liability_clock,
        g.liable_until_lc + g.progress_cap_ms,
    );
    assert_eq!(
        check(&parent, &current, &v, Some(g.start_height)).unwrap(),
        Some(ReleaseBlocker::LiabilityActive)
    );
    assert_eq!(
        check(&parent, &current, &v, Some(g.start_height - 1)).unwrap(),
        None
    );
    set_cell(
        &current.sccp_liability_clock,
        g.liable_until_lc + g.progress_cap_ms + 1,
    );
    assert_eq!(check(&parent, &current, &v, None).unwrap(), None);
    for foreign in [
        PublicLaneValidatorRecord {
            activation_height: 2,
            ..v.clone()
        },
        PublicLaneValidatorRecord {
            lane_id: LaneId::new(8),
            ..v.clone()
        },
        PublicLaneValidatorRecord {
            validator: authority(0x72),
            ..v.clone()
        },
    ] {
        set_cell(&current.sccp_liability_clock, 0);
        assert_eq!(check(&parent, &current, &foreign, None).unwrap(), None);
    }
}

#[test]
fn current_generation_and_parent_clearance_cannot_be_shortened_by_block_writes() {
    let v = validator();
    let mut g = generation(&v);
    let (mut parent, mut current) = worlds(&g);
    set_cell(&parent.sccp_committee_current, 7);
    set_cell(&current.sccp_liability_clock, u64::MAX);
    assert_eq!(
        check(&parent, &current, &v, None).unwrap(),
        Some(ReleaseBlocker::LiabilityActive)
    );
    set_cell(&parent.sccp_committee_current, 8);
    let clock = g.liable_until_lc + 1;
    set_cell(&current.sccp_liability_clock, clock);
    g.dest_cleared_lc = Some(g.start_lc);
    current.sccp_committee_generations.insert(7, g.clone());
    // The executing overlay's early-clearance value does not replace the original parent.
    assert_eq!(
        check(&parent, &current, &v, None).unwrap(),
        Some(ReleaseBlocker::LiabilityActive),
        "SC20 must retain liability until original destination clearance or the progress cap"
    );
    parent.sccp_committee_generations.insert(7, g);
    assert_eq!(check(&parent, &current, &v, None).unwrap(), None);
}

#[test]
fn pending_exact_offence_survives_liability_expiry_and_only_applied_releases_it() {
    let v = validator();
    let g = generation(&v);
    let (parent, mut current) = worlds(&g);
    set_cell(&current.sccp_liability_clock, u64::MAX);
    let id = insert_pending_claim(&mut current, &v, &g);
    let pool = current.sccp_forgery_offences.allocation_budget().clone();
    let retained = pool.reserved_bytes();
    assert_eq!(
        check(&parent, &current, &v, Some(g.start_height)).unwrap(),
        Some(ReleaseBlocker::PenaltyPending),
        "SC15 must retain an unbond while its exact recorded SCCP penalty is pending"
    );
    assert_eq!(
        pool.reserved_bytes(),
        retained,
        "temporary query ownership retires"
    );
    let mut record = current.consensus_evidence.view().get(&id).unwrap().clone();
    record.penalty_status = EvidencePenaltyStatus::Applied { height: 20 };
    publish_fixture_evidence(&current, id, record);
    {
        let cut = current.consensus_evidence.snapshot();
        let applied = cut.current().get(&id).unwrap();
        let pending = cut.revert_map().get(&id).unwrap().as_ref().unwrap();
        assert_eq!(pending.penalty_status, EvidencePenaltyStatus::Pending);
        assert_eq!(
            applied.penalty_status,
            EvidencePenaltyStatus::Applied { height: 20 }
        );
        assert!(pending.shares_body(applied));
    }
    assert_eq!(check(&parent, &current, &v, None).unwrap(), None);
    assert_eq!(pool.reserved_bytes(), retained);
}

#[test]
fn only_original_remaining_lots_wait_for_a_live_generation_or_its_pending_penalty() {
    let v = validator();
    let g = generation(&v);
    let (parent, mut current) = worlds(&g);
    let first = g.start_height;
    let later = request(first + 1, first + 3);
    let mut mixed = later.clone();
    mixed.lots.insert(first, Quantity::one());
    mixed.amount = Quantity::from(2_u32);
    for blocker in [
        ReleaseBlocker::LiabilityActive,
        ReleaseBlocker::PenaltyPending,
    ] {
        if blocker == ReleaseBlocker::PenaltyPending {
            set_cell(&current.sccp_liability_clock, u64::MAX);
            insert_pending_claim(&mut current, &v, &g);
        }
        let mut last = None;
        let scan = scan_stake_cuts(
            crate::smartcontracts::isi::sccp::eligibility::Current(&parent.view()),
            &current.view(),
            &v,
            first..=first,
            current.sccp_forgery_offences.allocation_budget(),
            |cut| {
                last = Some(cut);
                false
            },
        )
        .unwrap();
        assert_eq!(scan, None);
        assert_eq!(last, Some(first));
        assert_eq!(check(&parent, &current, &v, None).unwrap(), Some(blocker));
        assert_eq!(
            check_request(&parent, &current, &v, Some(&mixed)).unwrap(),
            Some(blocker)
        );
        assert_eq!(
            check_request(&parent, &current, &v, Some(&later)).unwrap(),
            None
        );
        assert_eq!(check(&parent, &current, &v, Some(first - 1)).unwrap(), None);
    }
    mixed.lots.clear();
    assert_eq!(
        check_request(&parent, &current, &v, Some(&mixed)),
        Err(ForgeryStorageError::Invalid)
    );
}

#[test]
fn generation_offences_selects_only_the_requested_generation() {
    let v = validator();
    let g = generation(&v);
    let (_, mut current) = worlds(&g);
    let id = insert_pending_claim(&mut current, &v, &g);
    let view = current.view();
    let mut entries = generation_offences(&view, g.generation);
    assert_eq!(
        entries.next().map(|(_, evidence)| evidence),
        Some(id.as_ref())
    );
    assert!(entries.next().is_none());
    assert!(
        generation_offences(&view, g.generation ^ 1)
            .next()
            .is_none()
    );
}

#[test]
fn missing_record_and_exhausted_original_query_pool_never_release() {
    let v = validator();
    let g = generation(&v);
    let (parent, mut current) = worlds(&g);
    set_cell(&current.sccp_liability_clock, u64::MAX);
    let id = insert_pending_claim(&mut current, &v, &g);
    let original = current.consensus_evidence.view().get(&id).unwrap().clone();
    {
        let removed = remove_fixture_evidence(&current, id);
        assert!(removed.shares_body(&original));
    }
    assert_eq!(
        check(&parent, &current, &v, None),
        Err(ForgeryStorageError::Invalid)
    );
    publish_fixture_evidence(&current, id, original);
    let pool = current.sccp_forgery_offences.allocation_budget().clone();
    let retained = pool.reserved_bytes();
    let limit = pool.limit_bytes();
    pool.set_limit_bytes(retained);
    assert!(matches!(
        check(&parent, &current, &v, None),
        Err(ForgeryStorageError::Storage(_))
    ));
    assert_eq!(pool.reserved_bytes(), retained);
    pool.set_limit_bytes(limit);
    assert_eq!(
        check(&parent, &current, &v, None).unwrap(),
        Some(ReleaseBlocker::PenaltyPending)
    );
}

#[test]
fn offence_record_with_a_foreign_generation_root_never_releases() {
    let v = validator();
    let g = generation(&v);
    let (parent, mut current) = worlds(&g);
    set_cell(&current.sccp_liability_clock, u64::MAX);
    let mut foreign = g.clone();
    foreign.committee_root[0] ^= 1;
    let id = insert_pending_claim(&mut current, &v, &foreign);
    let mut record = current.consensus_evidence.view().get(&id).unwrap().clone();
    record.penalty_status = EvidencePenaltyStatus::Applied { height: 20 };
    publish_fixture_evidence(&current, id, record);
    assert_eq!(
        check(&parent, &current, &v, None),
        Err(ForgeryStorageError::Invalid)
    );
}

#[test]
fn stored_offender_must_name_the_exact_captured_signer_slot() {
    let v = validator();
    let mut g = generation(&v);
    g.members[1] = g.members[0].take();
    let (parent, mut current) = worlds(&g);
    set_cell(&current.sccp_liability_clock, u64::MAX);
    let id = insert_pending_claim(&mut current, &v, &g);
    let mut record = current.consensus_evidence.view().get(&id).unwrap().clone();
    record.penalty_status = EvidencePenaltyStatus::Applied { height: 20 };
    publish_fixture_evidence(&current, id, record);
    assert_eq!(
        check(&parent, &current, &v, None),
        Err(ForgeryStorageError::Invalid)
    );
}

#[path = "reference_fixtures.rs"]
mod reference_fixtures;
