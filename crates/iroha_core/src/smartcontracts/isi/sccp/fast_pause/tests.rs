//! Component rules use explicit prestate; they issue no Parliament authority.
use super::*;
use crate::smartcontracts::isi::sccp::test_support::{
    authority, blank_state, header, sample_fast_pause, sample_pause_panel, sample_route,
};
use iroha_data_model::sccp::fast_pause::{
    SccpFastPauseRoundV1,
    SccpPanelRoleV1::{Backup, Primary},
};

fn panel(accepted: &[usize]) -> RetainedSccpPausePanel {
    let mut source = sample_pause_panel(1);
    source.drawn = (1..=15).map(authority).collect();
    source.accepted = accepted
        .iter()
        .map(|index| source.drawn[*index].clone())
        .collect();
    RetainedSccpPausePanel::admit(&source, &iroha_allocation::AllocationBudget::new(1 << 20))
        .unwrap()
}

/// Four recorded endorsements per role. The last signer arrived while another
/// signer was ineligible, so the original rounds have no latched conclusion.
fn pending_rounds(
    tx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
) -> [SccpFastPauseRoundV1; 2] {
    use iroha_data_model::{IntoKeyValue, Registrable, account::Account};

    let parameters = SccpParametersV1 {
        fast_pause_panel_seats: 5,
        ..SccpParametersV1::taira_default()
    };
    assert_eq!(parameters.fast_pause_panel_quorum(), 4);
    store::parameters::set(tx, Some(parameters));
    let mut route = sample_route(network);
    route.revisions.get_mut(&1).unwrap().activation = SccpRouteActivationV1::Bidirectional;
    store::routes::insert(tx, network, route).unwrap();
    let panel = panel(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    for id in &panel.drawn {
        let (_, account) = Account::new(id.clone()).build(id).into_key_value();
        tx.world.accounts.insert(id.clone(), account);
        tx.world.citizens.insert(
            id.clone(),
            crate::state::CitizenshipRecord::new(id.clone(), 10_u64.into(), 1),
        );
    }
    let rounds = [(Primary, panel.primary_id, 0), (Backup, panel.backup_id, 5)].map(
        |(role, panel_id, start)| {
            let round = SccpFastPauseRoundV1 {
                panel_id,
                panel_seq: panel.panel_seq,
                head: 0,
                opened_at_ms: panel.seated_at_ms,
                closes_at_ms: tx.block_unix_timestamp_ms() + 1,
                endorsers: panel.drawn[start..start + 4]
                    .iter()
                    .cloned()
                    .map(|id| {
                        let incident_digest =
                            *iroha_crypto::Hash::new(id.id_bytes().as_bytes()).as_ref();
                        (
                            id,
                            SccpFastPauseEndorsementV1 {
                                incident_digest,
                                recorded_at_height: 1,
                            },
                        )
                    })
                    .collect(),
                certify_due: false,
            };
            let retained =
                RetainedSccpFastPauseRound::admit(&round, tx.sccp_evidence_preparation_budget())
                    .unwrap();
            store::fast_pause_rounds::insert(tx, (network, role), retained).unwrap();
            round
        },
    );
    store::pause_panel::set(tx, Some(panel));
    rounds
}

#[test]
fn sccp_pause_panel_latches_restored_quorums_without_another_signature() {
    use crate::smartcontracts::isi::sccp::{
        eligibility::{Current, EligibilityRead},
        hook,
    };
    use iroha_data_model::block::consensus::SumeragiRootScope;
    use iroha_data_model::sccp::registry::SCCP_ROUTE_NETWORKS_V1 as NETWORKS;

    let mut state = blank_state();
    state.gov.citizenship_bond_amount = 10_u64.into();
    let candidate = header(2);
    let mut block = state.block(candidate);
    let mut tx = block.transaction();
    let mut rounds = NETWORKS.map(|network| pending_rounds(&mut tx, network));
    let missing = [authority(1), authority(6)].map(|id| tx.world.citizens.remove(id).unwrap());
    latch_restored_quorums(&mut tx).unwrap();
    assert!(!Current(&*tx.world).fast_pause_due());
    for citizen in missing {
        tx.world.citizens.insert(citizen.owner.clone(), citizen);
    }
    tx.apply();
    assert!(!Current(&block.world).fast_pause_due());

    // The finalizer observes the restored bonds even if committee inputs
    // are unavailable. Only the next positioned pass may decide a round.
    hook::finalize_block(&mut block, &candidate, None, SumeragiRootScope::Global).unwrap();
    assert!(
        Current(&block.world).fast_pause_due(),
        "restored quorum must latch without a duplicate signature"
    );
    assert!(store::fast_pauses::is_empty(&block.world));
    assert_eq!(
        store::fast_pause_rounds::iter(&block.world)
            .filter(|(_, round)| round.certify_due)
            .count(),
        NETWORKS.len() * 2,
    );
    let mut tx = block.transaction();
    tx.world.citizens.remove(authority(1));
    latch_restored_quorums(&mut tx).unwrap();
    for (network, pair) in NETWORKS.into_iter().zip(&mut rounds) {
        for (role, original) in [Primary, Backup].into_iter().zip(pair) {
            original.certify_due = true;
            let expected =
                RetainedSccpFastPauseRound::admit(original, tx.sccp_evidence_preparation_budget())
                    .unwrap();
            assert_eq!(
                store::fast_pause_rounds::get(&*tx.world, &(network, role)),
                Some(&expected),
                "preserve the endorsement evidence, deadline and latch through a later bond loss"
            );
        }
    }
}

#[test]
fn sccp_pause_panel_skips_stale_or_wrong_role_quorums_and_keeps_the_backup_independent() {
    let mut state = blank_state();
    state.gov.citizenship_bond_amount = 10_u64.into();
    let mut block = state.block(header(2));
    let network = SccpNetworkV1::EthereumMainnet;
    let mut tx = block.transaction();
    let [primary, backup] = pending_rounds(&mut tx, network);
    for stale in [
        SccpFastPauseRoundV1 {
            closes_at_ms: tx.block_unix_timestamp_ms(),
            ..primary.clone()
        },
        SccpFastPauseRoundV1 {
            head: 1,
            ..primary.clone()
        },
        SccpFastPauseRoundV1 {
            panel_seq: 2,
            ..primary.clone()
        },
        SccpFastPauseRoundV1 {
            panel_id: backup.panel_id,
            ..primary.clone()
        },
        SccpFastPauseRoundV1 {
            endorsers: backup.endorsers,
            ..primary
        },
    ] {
        let retained =
            RetainedSccpFastPauseRound::admit(&stale, tx.sccp_evidence_preparation_budget())
                .unwrap();
        store::fast_pause_rounds::insert(&mut tx, (network, Primary), retained.clone()).unwrap();
        latch_restored_quorums(&mut tx).unwrap();
        assert_eq!(
            store::fast_pause_rounds::get(&*tx.world, &(network, Primary)),
            Some(&retained)
        );
        assert!(
            store::fast_pause_rounds::get(&*tx.world, &(network, Backup))
                .unwrap()
                .certify_due
        );
    }
}

#[test]
fn sccp_pause_panel_restores_a_reserve_endorsement_only_when_the_seat_returns() {
    let mut state = blank_state();
    state.gov.citizenship_bond_amount = 10_u64.into();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let network = SccpNetworkV1::EthereumMainnet;
    let [mut primary, _] = pending_rounds(&mut tx, network);
    let panel = panel(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    // Reserve 11 endorsed while holding seat zero. Earlier reserve 10 has
    // since accepted, leaving 11 outside both panels until 10 loses eligibility.
    let fact = primary.endorsers.remove(&panel.drawn[0]).unwrap();
    primary.endorsers.insert(panel.drawn[11].clone(), fact);
    store::pause_panel::set(&mut tx, Some(panel.clone()));
    let key = (network, Primary);
    let round =
        RetainedSccpFastPauseRound::admit(&primary, tx.sccp_evidence_preparation_budget()).unwrap();
    store::fast_pause_rounds::insert(&mut tx, key, round.clone()).unwrap();
    latch_restored_quorums(&mut tx).unwrap();
    assert_eq!(
        store::fast_pause_rounds::get(&*tx.world, &key),
        Some(&round)
    );
    tx.world.citizens.remove(panel.drawn[10].clone());
    latch_restored_quorums(&mut tx).unwrap();
    assert!(
        store::fast_pause_rounds::get(&*tx.world, &key)
            .unwrap()
            .certify_due
    );
}

#[test]
fn sccp_pause_panel_refusing_the_second_round_rolls_back_both_latches() {
    use crate::state::{
        EvidencePreparationError as Preparation, StateStorageAdmissionError as Storage,
    };
    let mut state = blank_state();
    state.gov.citizenship_bond_amount = 10_u64.into();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    pending_rounds(&mut tx, SccpNetworkV1::EthereumMainnet);
    tx.apply();

    let mut tx = block.transaction();
    let layout = std::alloc::Layout::array::<(AccountId, SccpFastPauseEndorsementV1)>(4).unwrap();
    let (result, refused) =
        crate::test_allocations::refuse_layout_occurrence_during(layout, 1, || {
            latch_restored_quorums(&mut tx)
        });
    assert!(refused && result.is_err());
    assert!(matches!(tx.require_storage_admission(),
        Err(Storage::SccpEvidence(Preparation::Allocator { requested_bytes })) if requested_bytes == layout.size()));
    drop(tx);
    assert!(block.require_storage_admission().is_err());
    assert_eq!(store::fast_pause_rounds::len(&block.world), 2);
    assert!(store::fast_pause_rounds::iter(&block.world).all(|(_, round)| !round.certify_due));
}

#[test]
fn sccp_pause_seats_replace_only_unaccepted_in_primary_then_backup_order_at_deadline() {
    let panel = panel(&[1, 5, 10, 11, 12, 13, 14]);
    let before = seats(&panel, 5, panel.accept_until_ms - 1, u32::MAX).unwrap();
    assert_eq!(
        &before[..10],
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        "reserve replacement must wait until the exact acceptance deadline"
    );
    let at = seats(&panel, 5, panel.accept_until_ms, !(1 << 11) & !(1 << 1)).unwrap();
    assert_eq!(
        &at[..10],
        &[10, 1, 12, 13, 14, 5, 6, 7, 8, 9],
        "reserve replacement must be disjoint, eligible and primary-first"
    );
    assert!(!counts(
        &panel,
        &at,
        SccpPanelRoleV1::Primary,
        5,
        !(1 << 1),
        &panel.drawn[1]
    ));
    assert!(!counts(
        &panel,
        &at,
        SccpPanelRoleV1::Primary,
        5,
        u32::MAX,
        &panel.drawn[11]
    ));
}
#[test]
fn sccp_pause_acceptance_is_original_funded_and_preserves_draw_and_term() {
    let original = panel(&[10]);
    let source = &original.drawn[2];
    assert!(matches!(
        accepted_panel(
            &original,
            source,
            &iroha_allocation::AllocationBudget::new(0)
        ),
        Err(PauseRecordError::Admission(_))
    ));
    let budget = iroha_allocation::AllocationBudget::new(1 << 20);
    let accepted = accepted_panel(&original, source, &budget).unwrap();
    assert_eq!(accepted.drawn, original.drawn);
    assert_eq!(
        (accepted.accept_until_ms, accepted.term_ends_at_ms),
        (original.accept_until_ms, original.term_ends_at_ms)
    );
    assert!(accepted.accepted.binary_search(source).is_ok());
    assert!(original.accepted.binary_search(source).is_err());
    let occupied = budget.reserved_bytes();
    let same = accepted_panel(&accepted, source, &budget).unwrap();
    assert_eq!(budget.reserved_bytes(), occupied);
    drop(accepted);
    assert!(budget.reserved_bytes() > 0);
    drop(same);
    assert_eq!(budget.reserved_bytes(), 0);
}
#[test]
fn sccp_pause_conditions_bind_live_route_head_suspension_and_renewal_boundary() {
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let network = SccpNetworkV1::EthereumMainnet;
    let parameters = SccpParametersV1::taira_default();
    assert_eq!(
        conditions(&*tx.world, network, 0, 100, &parameters),
        Err(NoResult::NoLiveRevision)
    );
    let mut route = sample_route(network);
    route.revisions.get_mut(&1).unwrap().activation = SccpRouteActivationV1::InboundOnly;
    store::routes::insert(&mut tx, network, route).unwrap();
    assert!(conditions(&*tx.world, network, 0, 100, &parameters).is_ok());
    store::set_governance_revision(&mut tx, SccpGovernanceSubjectV1::FastHold(network), 1);
    assert_eq!(
        conditions(&*tx.world, network, 0, 100, &parameters),
        Err(NoResult::HeadChanged)
    );
    store::fast_pause_suspended_until_ms::insert(&mut tx, network, 101).unwrap();
    assert_eq!(
        conditions(&*tx.world, network, 1, 100, &parameters),
        Err(NoResult::Suspended)
    );
    let mut pause = sample_fast_pause(1);
    pause.until_ms = 1000 + parameters.fast_pause_renew_lead_ms;
    let retained = super::super::pause_record::RetainedSccpFastPause::admit(
        &pause,
        tx.sccp_evidence_preparation_budget(),
    )
    .unwrap();
    store::fast_pauses::insert(&mut tx, network, retained).unwrap();
    assert_eq!(
        conditions(&*tx.world, network, 1, 999, &parameters),
        Err(NoResult::RenewalWindowClosed)
    );
    assert!(conditions(&*tx.world, network, 1, 1000, &parameters).is_ok());
}
#[test]
fn sccp_pause_suspension_never_clears_active_parts_and_zero_removes_only_suspension() {
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let network = SccpNetworkV1::TonMainnet;
    let original = super::super::pause_record::RetainedSccpFastPause::admit(
        &sample_fast_pause(1),
        tx.sccp_evidence_preparation_budget(),
    )
    .unwrap();
    store::fast_pauses::insert(&mut tx, network, original.clone()).unwrap();
    suspend(&mut tx, network, 30).unwrap();
    assert_eq!(
        store::fast_pause_suspended_until_ms::get(&*tx.world, &network),
        Some(&8030)
    );
    assert_eq!(
        store::fast_pauses::get(&*tx.world, &network),
        Some(&original),
        "suspension must preserve every active fast-pause part"
    );
    suspend(&mut tx, network, 0).unwrap();
    assert!(store::fast_pause_suspended_until_ms::get(&*tx.world, &network).is_none());
    assert_eq!(
        store::fast_pauses::get(&*tx.world, &network),
        Some(&original)
    );
    assert!(
        suspend(
            &mut tx,
            network,
            3 * iroha_data_model::sccp::params::SCCP_MAX_FAST_PAUSE_MS_V1 + 1
        )
        .is_err()
    );
}

#[test]
fn sccp_pause_lift_compares_original_height_position_and_removes_only_the_matching_part() {
    use iroha_data_model::{
        governance::GovernanceAnchorV1,
        sccp::{events::SccpFastPausePartV1 as Part, fast_pause::SccpPassPositionV1},
    };
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let network = SccpNetworkV1::TonMainnet;
    let mut source = sample_fast_pause(1);
    source.enacted_at = SccpPassPositionV1 {
        height: 2,
        position: 5,
    };
    let original = super::super::pause_record::RetainedSccpFastPause::admit(
        &source,
        tx.sccp_evidence_preparation_budget(),
    )
    .unwrap();
    store::fast_pauses::insert(&mut tx, network, original.clone()).unwrap();
    for (height, position) in [(1, 99), (2, 4), (2, 5)] {
        lift(
            &mut tx,
            network,
            Part::Taira,
            GovernanceAnchorV1 {
                height,
                position,
                timestamp_ms: u64::MAX,
            },
        )
        .unwrap();
        assert_eq!(
            store::fast_pauses::get(&*tx.world, &network),
            Some(&original),
            "a resume cannot lift a pause enacted at or after its original casting-open position"
        );
        assert_eq!(
            store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
            0
        );
    }
    let newer = GovernanceAnchorV1 {
        height: 2,
        position: 6,
        timestamp_ms: 0,
    };
    lift(&mut tx, network, Part::Destination { revision: 2 }, newer).unwrap();
    assert_eq!(
        store::fast_pauses::get(&*tx.world, &network),
        Some(&original),
        "lifting an unheld part must preserve the complete hold"
    );
    assert_eq!(
        store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
        0
    );
    lift(&mut tx, network, Part::Destination { revision: 1 }, newer).unwrap();
    let remaining = store::fast_pauses::get(&*tx.world, &network).unwrap();
    assert!(remaining.taira);
    assert_eq!(remaining.revisions, [3]);
    lift(&mut tx, network, Part::Taira, newer).unwrap();
    assert_eq!(
        store::fast_pauses::get(&*tx.world, &network)
            .unwrap()
            .revisions,
        [3]
    );
    lift(&mut tx, network, Part::Destination { revision: 3 }, newer).unwrap();
    assert!(store::fast_pauses::get(&*tx.world, &network).is_none());
    assert_eq!(
        store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
        3
    );
    lift(&mut tx, network, Part::Taira, newer).unwrap();
    assert_eq!(
        store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
        3,
        "an absent hold must not consume a FastHold revision"
    );
}

#[test]
fn sccp_pause_lift_uses_s0_height_before_position_and_preserves_expired_hold() {
    use iroha_data_model::{
        governance::GovernanceAnchorV1,
        sccp::{events::SccpFastPausePartV1 as Part, fast_pause::SccpPassPositionV1},
    };
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let network = SccpNetworkV1::TonMainnet;
    let mut source = sample_fast_pause(1);
    source.enacted_at = SccpPassPositionV1 {
        height: 1,
        position: u32::MAX,
    };
    let s0 = GovernanceAnchorV1 {
        height: 2,
        position: 0,
        timestamp_ms: 0,
    };
    let original = super::super::pause_record::RetainedSccpFastPause::admit(
        &source,
        tx.sccp_evidence_preparation_budget(),
    )
    .unwrap();
    store::fast_pauses::insert(&mut tx, network, original).unwrap();
    lift(&mut tx, network, Part::Taira, s0).unwrap();
    let remaining = store::fast_pauses::get(&*tx.world, &network).unwrap();
    assert!(
        !remaining.taira,
        "s0 height must take precedence over position"
    );
    assert_eq!(remaining.revisions, [1, 3]);
    assert_eq!(
        store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
        1
    );

    source.until_ms = tx.block_unix_timestamp_ms();
    let expired = super::super::pause_record::RetainedSccpFastPause::admit(
        &source,
        tx.sccp_evidence_preparation_budget(),
    )
    .unwrap();
    store::fast_pauses::insert(&mut tx, network, expired.clone()).unwrap();
    lift(&mut tx, network, Part::Taira, s0).unwrap();
    assert_eq!(
        store::fast_pauses::get(&*tx.world, &network),
        Some(&expired),
        "lifting never cleans up an expired fast-pause owner"
    );
    assert_eq!(
        store::governance_revision(&*tx.world, &SccpGovernanceSubjectV1::FastHold(network)),
        1
    );
}

#[test]
fn sccp_pause_original_account_refusal_survives_scope_retirement_and_carrier_mapping() {
    use crate::state::{
        EvidencePreparationError as Preparation, StateStorageAdmissionError as Storage,
    };
    use norito::core::{DecodeLimits, DecodeLocalRefusalKind, with_decode_limits_scope};
    let original = panel(&[10]);
    let budget = iroha_allocation::AllocationBudget::new(1 << 20);
    // Fixed commitments copy inline, so panel admission funds its two real
    // vectors without spending the enclosing decoder's allocation quota.
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let accepted = with_decode_limits_scope(limits, || {
        accepted_panel(&original, &original.drawn[2], &budget)
    })
    .unwrap();
    assert!(accepted.accepted.contains(&original.drawn[2]));
    drop(accepted);
    // Exercise the account-error carrier with a real decoder refusal from
    // the canonical account sequence after the enclosing scope has retired.
    let wire = norito::encode_canonical(&original.drawn).unwrap();
    let attempt = with_decode_limits_scope(limits, || {
        norito::core::classify_decode_attempt(|| norito::decode_canonical::<Vec<AccountId>>(&wire))
    })
    .unwrap_err();
    let captured = attempt.local_refusal().expect("original enclosing refusal");
    assert_eq!(captured.kind(), DecodeLocalRefusalKind::EnclosingLimit);
    assert_eq!(
        budget.reserved_bytes(),
        0,
        "partial graph refunds its original charges"
    );
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let _ = construction_error(&mut tx, PauseRecordError::Account(attempt));
    let Err(Storage::SccpEvidence(Preparation::DecodeResource(retained))) =
        tx.require_storage_admission()
    else {
        panic!("carrier must retain the exact local refusal");
    };
    assert_eq!(retained, captured);
    drop(tx);
    assert!(
        block.require_storage_admission().is_err(),
        "discard must not erase original refusal"
    );
    let restored = accepted_panel(&original, &original.drawn[2], &budget).unwrap();
    assert!(restored.accepted.contains(&original.drawn[2]));
    drop(restored);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn sccp_pause_real_accepted_vector_refusal_keeps_the_original_layout_and_rolls_back() {
    use crate::state::{
        EvidencePreparationError as Preparation, StateStorageAdmissionError as Storage,
    };
    let original = panel(&[10]);
    let budget = iroha_allocation::AllocationBudget::new(1 << 20);
    let layout = std::alloc::Layout::array::<AccountId>(original.accepted.len() + 1).unwrap();
    let (result, refused) = crate::test_allocations::refuse_one_layout_during(layout, || {
        accepted_panel(&original, &original.drawn[2], &budget)
    });
    assert!(refused);
    let error = result.unwrap_err();
    assert!(matches!(error, PauseRecordError::Allocator { bytes } if bytes == layout.size()));
    assert_eq!(budget.reserved_bytes(), 0);
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let _ = construction_error(&mut tx, error);
    assert!(matches!(tx.require_storage_admission(),
        Err(Storage::SccpEvidence(Preparation::Allocator { requested_bytes })) if requested_bytes == layout.size()));
    drop(tx);
    assert!(block.require_storage_admission().is_err());
    assert!(!original.accepted.contains(&original.drawn[2]));
    let retry = accepted_panel(&original, &original.drawn[2], &budget).unwrap();
    assert!(retry.accepted.contains(&original.drawn[2]));
    drop(retry);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn sccp_pause_protocol_and_replayed_account_diagnostics_do_not_poison_carrier() {
    use norito::core::{
        DecodeLimits, classify_decode_attempt, reserve_decode_allocation, with_decode_limits_scope,
    };
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let captured = with_decode_limits_scope(limits, || {
        classify_decode_attempt(|| reserve_decode_allocation(1))
    })
    .unwrap_err();
    let diagnostic = captured.error().decode_resource_error().unwrap();
    let errors = [
        classify_decode_attempt(|| {
            with_decode_limits_scope(limits, || reserve_decode_allocation(1))
        })
        .unwrap_err(),
        classify_decode_attempt(|| Err::<(), _>(captured.into_error())).unwrap_err(),
        classify_decode_attempt(|| Err::<(), _>(norito::core::Error::from(diagnostic)))
            .unwrap_err(),
    ];
    for attempt in errors {
        assert!(attempt.local_refusal().is_none());
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut tx = block.transaction();
        let _ = construction_error(&mut tx, PauseRecordError::Account(attempt));
        tx.require_storage_admission().unwrap();
    }
}
