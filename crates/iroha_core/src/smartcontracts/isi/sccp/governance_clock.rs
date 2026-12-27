//! SCCP's items of the one block-start pass: the rank-three items of G2a and the same-pass
//! emergency enactments of G3 (`specs/sccp.md` §4.7.2).
//!
//! [`SccpPassOwnerV1`] lists them into the cursor the Parliament owner begins
//! (`parliament_iface`), so they share its budget and positions with every other item. It
//! holds no budget or position of its own.

use core::marker::PhantomData;

use iroha_data_model::{
    bridge::SccpNetworkV1, governance::GovernanceAnchorV1, sccp::fast_pause::SccpPanelRoleV1,
};
use mv::storage::StorageReadOnly as _;

use super::{
    fast_pause::certification::{self, CertifiedPause},
    keepalive::DueWorkUnavailable,
    parliament_iface::{ForeignPassOwnerV1, GovernancePassItemV1},
    reconciliation_store, store,
};
use crate::state::{StateBlock, StateBlockStartError, WorldReadOnly as _};

/// At most two panels for each of the external networks.
const PANELS: usize = 2 * iroha_data_model::sccp::registry::SCCP_ROUTE_NETWORKS_V1.len();

/// SCCP's owner of its items in one block-start pass.
pub(crate) struct SccpPassOwnerV1<E> {
    /// Panels this pass certified in G2a, awaiting their enactment in G3 of the same pass.
    /// No certificate survives its pass.
    certified: [Option<((SccpNetworkV1, SccpPanelRoleV1), CertifiedPause)>; PANELS],
    stage: PhantomData<fn() -> E>,
}

impl<E> Default for SccpPassOwnerV1<E> {
    fn default() -> Self {
        Self {
            certified: std::array::from_fn(|_| None),
            stage: PhantomData,
        }
    }
}

/// An item this owner does not own, or an occurrence that left its source.
fn unavailable<T, E: std::fmt::Debug>() -> Result<T, StateBlockStartError<E>> {
    Err(StateBlockStartError::GovernanceDueUnavailable(
        DueWorkUnavailable,
    ))
}

impl<E: std::fmt::Debug> ForeignPassOwnerV1 for SccpPassOwnerV1<E> {
    type Error = StateBlockStartError<E>;

    fn has_due_work(&self, state: &StateBlock<'_>) -> bool {
        store::fast_pause_rounds::iter(&state.world).any(|(_, round)| round.certify_due)
            || reconciliation_store::earliest_due(&state.world, state._curr_block.creation_time_ms)
                .is_some()
    }

    /// Rank three: a pause conclusion is due at the block time, and a reconciliation end
    /// keeps its original `closes_at_ms`, so overdue windows precede newly due conclusions.
    fn g2a_items(
        &mut self,
        state: &StateBlock<'_>,
        limit: usize,
    ) -> Result<Vec<GovernancePassItemV1>, Self::Error> {
        let time = state._curr_block.creation_time_ms;
        let mut items = Vec::new();
        for ((network, role), round) in store::fast_pause_rounds::iter(&state.world) {
            if round.certify_due {
                if items.len() == PANELS {
                    return Err(StateBlockStartError::Policy(
                        "SCCP panel round key bound exceeded".into(),
                    ));
                }
                items.push(GovernancePassItemV1::PauseConclusion {
                    due_ms: time,
                    network: *network,
                    role: *role,
                });
            }
        }
        // The ordered deadline index: only the due prefix is read, never the records.
        items.extend(
            state
                .world
                .sccp_reconciliation_due()
                .iter()
                .take_while(|(key, ())| key.0 <= time)
                .take(limit)
                .map(
                    |(&(due_ms, network, revision), ())| GovernancePassItemV1::Reconciliation {
                        due_ms,
                        network,
                        revision,
                    },
                ),
        );
        // Overdue ends precede today's conclusions. Truncate only after merging using
        // the same time, network, kind and role/revision order as the shared cursor.
        GovernancePassItemV1::order(&mut items);
        items.truncate(limit);
        Ok(items)
    }

    fn g3_items(&mut self, _: &StateBlock<'_>) -> Result<Vec<GovernancePassItemV1>, Self::Error> {
        Ok(self
            .certified
            .iter()
            .flatten()
            .map(|((network, role), _)| GovernancePassItemV1::EnactPause {
                network: *network,
                role: *role,
            })
            .collect())
    }

    fn is_live(
        &self,
        state: &StateBlock<'_>,
        item: GovernancePassItemV1,
    ) -> Result<bool, Self::Error> {
        match item {
            GovernancePassItemV1::PauseConclusion { network, role, .. } => Ok(
                store::fast_pause_rounds::get(&state.world, &(network, role))
                    .is_some_and(|round| round.certify_due),
            ),
            GovernancePassItemV1::Reconciliation {
                due_ms,
                network,
                revision,
            } => Ok(state
                .world
                .sccp_reconciliation_due()
                .get(&(due_ms, network, revision))
                .is_some()),
            GovernancePassItemV1::EnactPause { network, role } => Ok(self
                .certified
                .iter()
                .flatten()
                .any(|(key, _)| *key == (network, role))),
            _ => unavailable(),
        }
    }

    fn apply(
        &mut self,
        state: &mut StateBlock<'_>,
        item: GovernancePassItemV1,
        at: GovernanceAnchorV1,
    ) -> Result<(), Self::Error> {
        if at.height != state._curr_block.height().get()
            || at.timestamp_ms != state._curr_block.creation_time_ms
        {
            return unavailable();
        }
        match item {
            GovernancePassItemV1::PauseConclusion {
                network,
                role,
                due_ms,
            } => {
                if due_ms != at.timestamp_ms {
                    return unavailable();
                }
                if let Some(certified) = certification::certify(state, network, role)? {
                    let Some(slot) = self.certified.iter_mut().find(|slot| slot.is_none()) else {
                        return Err(StateBlockStartError::Policy(
                            "SCCP panel round key bound exceeded".into(),
                        ));
                    };
                    *slot = Some(((network, role), certified));
                }
            }
            GovernancePassItemV1::Reconciliation {
                network,
                revision,
                due_ms,
            } => {
                if reconciliation_store::get(&state.world, &(network, revision))
                    .is_none_or(|record| record.closes_at_ms != due_ms)
                {
                    return unavailable();
                }
                let mut tx = state
                    .try_transaction()
                    .map_err(StateBlockStartError::Storage)?;
                let result = super::reconciliation::end_one(&mut tx, network, revision);
                tx.require_storage_admission()
                    .map_err(StateBlockStartError::Storage)?;
                // A verifier can return an instruction error while retaining a local
                // refusal in the child. Export its original owner before classifying
                // a deterministic verdict or consuming the positioned occurrence.
                tx.ensure_execution_ready()
                    .map_err(StateBlockStartError::ExecutionDeferred)?;
                match result {
                    Ok(true) => tx.apply(),
                    Ok(false) => return unavailable(),
                    Err(error) => return Err(StateBlockStartError::Policy(error.to_string())),
                }
            }
            GovernancePassItemV1::EnactPause { network, role } => {
                let Some((_, certified)) = self
                    .certified
                    .iter_mut()
                    .find(|slot| {
                        slot.as_ref()
                            .is_some_and(|(key, _)| *key == (network, role))
                    })
                    .and_then(Option::take)
                else {
                    return unavailable();
                };
                certification::enact(state, certified, at.position)?;
            }
            _ => return unavailable(),
        }
        state
            .require_storage_admission()
            .map_err(StateBlockStartError::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::{
        parliament_iface::{NoParliamentV1, run_governance_pass},
        test_support::{blank_state, header},
    };

    type Owner = SccpPassOwnerV1<()>;

    #[test]
    fn an_idle_chain_lists_no_sccp_item_and_begins_no_cursor() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut owner = Owner::default();
        assert!(!owner.has_due_work(&block));
        assert!(owner.g2a_items(&block, 8).unwrap().is_empty());
        assert!(owner.g3_items(&block).unwrap().is_empty());
        let mut reached = false;
        let report = run_governance_pass(&mut block, None::<NoParliamentV1>, &mut owner, |_| {
            reached = true;
            Ok(())
        })
        .unwrap();
        assert!(
            reached,
            "the step before the enactments runs on every block"
        );
        assert!(!report.governance_due_applied());
        assert!(report.rows.rows().is_empty());
    }

    fn ready_pause_rounds(
        block: &mut StateBlock<'_>,
        network: SccpNetworkV1,
        primary_bond: u64,
        with_backup: bool,
    ) -> iroha_data_model::sccp::fast_pause::SccpPausePanelV1 {
        use crate::smartcontracts::isi::sccp::{
            pause_record::{RetainedSccpFastPauseRound, RetainedSccpPausePanel},
            test_support::{sample_fast_pause_round, sample_pause_panel, sample_route},
        };
        use iroha_data_model::{
            IntoKeyValue, Registrable,
            account::Account,
            sccp::{
                fast_pause::SccpFastPauseEndorsementV1, params::SccpParametersV1,
                registry::SccpRouteActivationV1,
            },
        };

        let mut panel = sample_pause_panel(1);
        panel.drawn.truncate(18);
        panel.accepted = panel.drawn.iter().cloned().collect();
        let mut tx = block.transaction();
        store::parameters::set(&mut tx, Some(SccpParametersV1::taira_default()));
        let mut route = sample_route(network);
        route.revisions.get_mut(&1).unwrap().activation = SccpRouteActivationV1::Bidirectional;
        store::routes::insert(&mut tx, network, route).unwrap();
        let retained =
            RetainedSccpPausePanel::admit(&panel, tx.sccp_evidence_preparation_budget()).unwrap();
        store::pause_panel::set(&mut tx, Some(retained));
        for (role, panel_id, start) in [
            (SccpPanelRoleV1::Primary, panel.primary_id, 0),
            (SccpPanelRoleV1::Backup, panel.backup_id, 9),
        ] {
            if role == SccpPanelRoleV1::Backup && !with_backup {
                continue;
            }
            let mut round = sample_fast_pause_round(1);
            round.panel_id = panel_id;
            round.head = 0;
            round.closes_at_ms = 9_000;
            round.certify_due = true;
            round.endorsers.clear();
            for id in &panel.drawn[start..start + 6] {
                let (_, account) = Account::new(id.clone()).build(id).into_key_value();
                tx.world.accounts.insert(id.clone(), account);
                let bond = if id == &panel.drawn[0] {
                    primary_bond
                } else {
                    10
                };
                tx.world.citizens.insert(
                    id.clone(),
                    crate::state::CitizenshipRecord::new(id.clone(), bond.into(), 1),
                );
                round.endorsers.insert(
                    id.clone(),
                    SccpFastPauseEndorsementV1 {
                        incident_digest: [7; 32],
                        recorded_at_height: 1,
                    },
                );
            }
            let round =
                RetainedSccpFastPauseRound::admit(&round, tx.sccp_evidence_preparation_budget())
                    .unwrap();
            store::fast_pause_rounds::insert(&mut tx, (network, role), round).unwrap();
        }
        tx.apply();
        panel
    }

    #[test]
    fn sccp_pause_rechecks_bond_changes_between_the_positioned_conclusion_and_enactment() {
        use iroha_data_model::{
            events::{EventBox, data::DataEvent},
            sccp::{
                events::{SccpEvent, SccpFastPauseNoResultReasonV1 as NoResult},
                fast_pause::SccpPanelRoleV1::{Backup, Primary},
                governance::SccpGovernanceSubjectV1,
            },
        };
        let network = SccpNetworkV1::EthereumMainnet;
        let subject = SccpGovernanceSubjectV1::FastHold(network);
        for (before, after, backup, processed, winner) in [
            (9, 10_u64, false, 1, None),
            (10, 9, false, 2, None),
            (10, 10, false, 2, Some((Primary, 1))),
            (10, 9, true, 4, Some((Backup, 3))),
            (10, 10, true, 4, Some((Primary, 2))),
        ] {
            let mut state = blank_state();
            state.gov.citizenship_bond_amount = 10_u64.into();
            let mut block = state.block(header(2));
            let panel = ready_pause_rounds(&mut block, network, before, backup);
            let mut owner = Owner::default();
            let report =
                run_governance_pass(&mut block, None::<NoParliamentV1>, &mut owner, |state| {
                    // Earlier G3 work can change a primary bond after both panels certify.
                    let mut tx = state.transaction();
                    let member = &panel.drawn[0];
                    tx.world.citizens.insert(
                        member.clone(),
                        crate::state::CitizenshipRecord::new(member.clone(), after.into(), 1),
                    );
                    tx.apply();
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.processed, processed);
            assert!(report.rows.rows().is_empty());
            assert!(!owner.has_due_work(&block));
            assert_eq!(store::fast_pause_rounds::iter(&block.world).count(), 0);
            assert_eq!(
                store::governance_revision(&block.world, &subject),
                u64::from(winner.is_some())
            );
            let pause = store::fast_pauses::get(&block.world, &network);
            assert_eq!(
                pause.map(|p| (p.panel_id, p.enacted_at.height, p.enacted_at.position)),
                winner.map(|(role, position)| (
                    if role == Primary {
                        panel.primary_id
                    } else {
                        panel.backup_id
                    },
                    2,
                    position
                ))
            );
            let mut failures = block
                .world
                .pending_external_events()
                .iter()
                .filter_map(|event| {
                    if let EventBox::Data(data) = event
                        && let DataEvent::Sccp(SccpEvent::FastPauseNoResult(row)) = data.as_ref()
                    {
                        Some((row.panel_id, row.reason))
                    } else {
                        None
                    }
                });
            let expected = if before < 10 || after < 10 {
                Some((panel.primary_id, NoResult::InsufficientEligibleEndorsements))
            } else {
                backup.then_some((panel.backup_id, NoResult::HeadChanged))
            };
            assert_eq!(failures.next(), expected);
            assert!(failures.next().is_none());
        }
    }

    #[test]
    fn sccp_pause_size_changes_recheck_draw_and_quorum_at_both_positions() {
        use iroha_data_model::{
            events::{EventBox, data::DataEvent},
            sccp::{
                events::{SccpEvent, SccpFastPauseNoResultReasonV1 as NoResult},
                params::SccpParametersV1,
            },
        };
        let network = SccpNetworkV1::EthereumMainnet;
        // The same 18-member draw admits k=9 or k=7, but never k=5.
        for (at_g3, seats) in [(false, 5), (true, 5), (false, 7), (true, 7)] {
            let mut state = blank_state();
            state.gov.citizenship_bond_amount = 10_u64.into();
            let mut block = state.block(header(2));
            let panel = ready_pause_rounds(&mut block, network, 10, false);
            let resize = |state: &mut StateBlock<'_>| {
                let mut tx = state.transaction();
                let parameters = SccpParametersV1 {
                    fast_pause_panel_seats: seats,
                    ..SccpParametersV1::taira_default()
                };
                store::parameters::set(&mut tx, Some(parameters));
                // Exactly five eligible endorsers remain. This is a quorum at
                // the new seven-seat size, below the old nine-seat threshold.
                tx.world.citizens.remove(panel.drawn[0].clone());
                tx.apply();
            };
            if !at_g3 {
                resize(&mut block);
            }
            let mut owner = Owner::default();
            let report =
                run_governance_pass(&mut block, None::<NoParliamentV1>, &mut owner, |state| {
                    if at_g3 {
                        resize(state);
                    }
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.processed, if !at_g3 && seats == 5 { 1 } else { 2 });
            assert!(!owner.has_due_work(&block));
            assert!(store::fast_pause_rounds::is_empty(&block.world));
            let enacted = store::fast_pauses::get(&block.world, &network);
            if seats == 7 {
                assert_eq!(enacted.unwrap().panel_id, panel.primary_id);
            } else {
                assert!(enacted.is_none());
                assert!(block.world.pending_external_events().iter().any(|event| {
                    matches!(event, EventBox::Data(data) if matches!(data.as_ref(),
                        DataEvent::Sccp(SccpEvent::FastPauseNoResult(row))
                            if row.panel_id == panel.primary_id && row.reason == NoResult::PanelChanged))
                }));
            }
        }
    }

    #[test]
    fn an_item_of_another_owner_or_a_lost_occurrence_is_never_applied() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut owner = Owner::default();
        let network = SccpNetworkV1::EthereumMainnet;
        let role = SccpPanelRoleV1::Primary;
        let at = GovernanceAnchorV1 {
            height: 2,
            position: 0,
            timestamp_ms: block._curr_block.creation_time_ms,
        };
        // Occurrences that are not in their source lapse.
        for item in [
            GovernancePassItemV1::PauseConclusion {
                due_ms: 0,
                network,
                role,
            },
            GovernancePassItemV1::Reconciliation {
                due_ms: 0,
                network,
                revision: 1,
            },
            GovernancePassItemV1::EnactPause { network, role },
        ] {
            assert!(!owner.is_live(&block, item).unwrap());
        }
        // No certificate of this pass exists: nothing is enacted.
        assert!(matches!(
            owner.apply(
                &mut block,
                GovernancePassItemV1::EnactPause { network, role },
                at
            ),
            Err(StateBlockStartError::GovernanceDueUnavailable(_))
        ));
        // Parliament's items never reach SCCP.
        let foreign = GovernancePassItemV1::HeightProgress;
        assert!(matches!(
            owner.is_live(&block, foreign),
            Err(StateBlockStartError::GovernanceDueUnavailable(_))
        ));
        assert!(matches!(
            owner.apply(&mut block, foreign, at),
            Err(StateBlockStartError::GovernanceDueUnavailable(_))
        ));
    }

    #[test]
    fn sccp_prefix_merges_before_truncation_and_rejects_a_replaced_deadline() {
        use crate::smartcontracts::isi::sccp::{
            pause_record::RetainedSccpFastPauseRound, test_support::sample_fast_pause_round,
        };
        use iroha_data_model::sccp::reconciliation::SccpReconciliationStateV1;
        let state = blank_state();
        let mut block = state.block(header(2));
        let now = block._curr_block.creation_time_ms;
        let network = SccpNetworkV1::TonMainnet;
        let role = SccpPanelRoleV1::Primary;
        let mut round = sample_fast_pause_round(1);
        round.certify_due = true;
        let retained = RetainedSccpFastPauseRound::admit(
            &round,
            &iroha_allocation::AllocationBudget::new(1 << 20),
        )
        .unwrap();
        block
            .world
            .sccp_fast_pause_rounds
            .insert((network, role), retained);
        let mut tx = block.transaction();
        for (revision, closes_at_ms) in [(1, now), (2, now - 2)] {
            reconciliation_store::put(
                &mut tx,
                (network, revision),
                SccpReconciliationStateV1 {
                    opened_at_ms: 1,
                    closes_at_ms,
                    forged_supply: 0,
                    rho: None,
                    settled_face: 0,
                },
            )
            .unwrap();
        }
        tx.apply();
        let mut owner = Owner::default();
        let overdue = GovernancePassItemV1::Reconciliation {
            due_ms: now - 2,
            network,
            revision: 2,
        };
        let pause = GovernancePassItemV1::PauseConclusion {
            due_ms: now,
            network,
            role,
        };
        assert!(owner.g2a_items(&block, 0).unwrap().is_empty());
        assert_eq!(owner.g2a_items(&block, 1).unwrap(), vec![overdue]);
        assert_eq!(owner.g2a_items(&block, 2).unwrap(), vec![overdue, pause]);
        let at = GovernanceAnchorV1 {
            height: 2,
            position: 0,
            timestamp_ms: now,
        };
        let stale = GovernancePassItemV1::Reconciliation {
            due_ms: now - 1,
            network,
            revision: 2,
        };
        assert!(owner.apply(&mut block, stale, at).is_err());
        assert!(
            owner
                .apply(&mut block, overdue, GovernanceAnchorV1 { height: 1, ..at })
                .is_err()
        );
        assert!(owner.is_live(&block, overdue).unwrap());
    }

    #[test]
    fn sccp_rank_three_union_orders_due_time_network_kind_then_role_or_revision() {
        // The cursor's order key is the union key: time, rank three, network, kind (a pause
        // conclusion before a reconciliation end), then role or revision.
        use crate::governance::parliament_anonymous::pass::GovernancePassSegmentV1;
        let state = blank_state();
        let mut header = header(2);
        header.creation_time_ms = 10_000;
        let mut block = state.block(header);
        let time = block._curr_block.creation_time_ms;
        let network = SccpNetworkV1::EthereumMainnet;
        let primary = GovernancePassItemV1::PauseConclusion {
            due_ms: time,
            network,
            role: SccpPanelRoleV1::Primary,
        };
        let backup = GovernancePassItemV1::PauseConclusion {
            due_ms: time,
            network,
            role: SccpPanelRoleV1::Backup,
        };
        let overdue = GovernancePassItemV1::Reconciliation {
            due_ms: time - 1,
            network,
            revision: 9,
        };
        let now = GovernancePassItemV1::Reconciliation {
            due_ms: time,
            network,
            revision: 1,
        };
        let other = GovernancePassItemV1::PauseConclusion {
            due_ms: time,
            network: SccpNetworkV1::BscMainnet,
            role: SccpPanelRoleV1::Primary,
        };
        let mut seen = Vec::new();
        crate::governance::parliament_anonymous::pass::order_for_test(
            &mut block,
            GovernancePassSegmentV1::G2a,
            vec![other, now, backup, overdue, primary],
            &mut seen,
        );
        let expected = if SccpNetworkV1::EthereumMainnet < SccpNetworkV1::BscMainnet {
            vec![overdue, primary, backup, now, other]
        } else {
            vec![overdue, other, primary, backup, now]
        };
        assert_eq!(seen, expected);
    }
}
