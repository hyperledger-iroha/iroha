//! Check quarantine funding, the rank-three close and subsequent debits (§4.10 R1–R5).

use super::*;
use crate::smartcontracts::isi::sccp::reconciliation_store::{Key, Mode, Records, Refunds};
use iroha_data_model::sccp::{
    inbound::SccpInboundStatusV1 as Inbound,
    outbound::SccpOutboundStatusV1 as Outbound,
    reconciliation::{SccpReconciliationRatioV1 as Rate, SccpReconciliationStateV1},
    risk::{SccpRiskV1, risk_key},
};
use mv::storage::History;

/// A quarantine present throughout the block prevents new locks, incoming
/// bounces and all discharges until the positioned close. Only a contribution
/// to an open reconciliation can raise liability. Enrollment can continue
/// after a contribution, so the final pending face bounds every such raise.
fn validate_held(
    records: &History<'_, Key, SccpReconciliationStateV1, Mode>,
    risk: &History<'_, u64, SccpRiskV1>,
    routes: &History<'_, SccpNetworkV1, SccpRouteV1>,
    refunds: &History<'_, Key, u128, Mode>,
    inbound: &History<'_, [u8; 32], SccpInboundRecordV1>,
    outbound: &History<'_, [u8; 32], SccpOutboundMessageRecordV1>,
) -> Result<(), SccpRestoreError> {
    let mismatch = || {
        SccpRestoreError::from(invalid(
            "sccp_reconciliations",
            "unpriced quarantine lost backing, exceeded contribution limits or settled a claim",
        ))
    };
    for (&network, prior) in routes.revert_map().iter() {
        let Some(prior) = prior else { continue };
        for (&revision, old) in &prior.revisions {
            if old.quarantine.is_none() {
                continue;
            }
            let key = (network, revision);
            let record = records.current().get(&key);
            if record.is_some_and(|r| r.rho.is_some()) {
                continue;
            }
            let liability = routes
                .current()
                .get(&network)
                .and_then(|route| route.revisions.get(&revision))
                .ok_or_else(mismatch)?
                .liability;
            if liability < old.liability {
                return Err(mismatch());
            }
            if liability > old.liability {
                let burns = risk
                    .current()
                    .get(&risk_key(network, revision))
                    .map_or(0, |row| row.pending_inbound_amount);
                let priority = refunds.current().get(&key).copied().unwrap_or(0);
                if record.is_none() || liability > burns.saturating_add(priority) {
                    return Err(mismatch());
                }
            }
        }
    }
    // A simultaneous contribution or enrollment could mask a discharge in
    // aggregate balances. Include direct proof-to-terminal transitions too.
    let held = |network, revision| {
        routes
            .get_before_block(&network)
            .and_then(|route| route.revisions.get(&revision))
            .is_some_and(|r| r.quarantine.is_some())
            && records
                .current()
                .get(&(network, revision))
                .is_none_or(|r| r.rho.is_none())
    };
    for (id, old) in inbound.revert_map().iter() {
        if let Some(now) = inbound.current().get(id)
            && !now.status.is_pending()
            && old.as_ref().is_none_or(|r| r.status.is_pending())
            && held(now.network, now.revision)
        {
            return Err(mismatch());
        }
    }
    for (id, old) in outbound.revert_map().iter() {
        if let Some(now) = outbound.current().get(id)
            && matches!(now.status, Outbound::Refunded(_) | Outbound::Stranded(_))
            && old.as_ref().is_none_or(|r| r.status != now.status)
            && held(now.network, now.revision)
        {
            return Err(mismatch());
        }
    }
    Ok(())
}

/// The positioned close precedes transactions. The predecessor supplies the entire
/// population and backing, even if the closing block settles some claims immediately.
/// Quarantine prevents new locks and incoming bounces, and contributions end at close.
pub(super) fn validate_pricing(
    records: &mut Records,
    risk: &mut Storage<u64, SccpRiskV1>,
    routes: &mut Storage<SccpNetworkV1, SccpRouteV1>,
    refunds: &mut Refunds,
    inbound: &mut Storage<[u8; 32], SccpInboundRecordV1>,
    outbound: &mut Storage<[u8; 32], SccpOutboundMessageRecordV1>,
    budget: &AllocationBudget,
) -> Result<(), SccpRestoreError> {
    let records = records.history();
    let priced = |key: &Key| records.current().get(key).is_some_and(|r| r.rho.is_some());
    let mismatch = || {
        SccpRestoreError::from(invalid(
            "sccp_reconciliations",
            "price or liability differs from the original population and discharges",
        ))
    };
    let risk = risk.history();
    let routes = routes.history();
    let refunds = refunds.history();
    let inbound = inbound.history();
    let outbound = outbound.history();
    validate_held(&records, &risk, &routes, &refunds, &inbound, &outbound)?;
    if !records.current().iter().any(|(_, r)| r.rho.is_some()) {
        return Ok(());
    }
    let sums = Refunds::try_new_admitted(budget.clone())?;
    sums.try_with_admitted_block(|block| {
        let mut debit = |key: Key, amount: u128| {
            if amount == 0 {
                return Ok(());
            }
            let next = block
                .get(&key)
                .copied()
                .unwrap_or(0)
                .checked_add(amount)
                .ok_or_else(mismatch)?;
            block
                .try_insert_admitted(key, next)
                .map(|_| ())
                .map_err(|(_, error)| SccpRestoreError::Storage(error))
        };
        // validate_release_history has already checked each gross burn payout.
        for (id, old) in inbound.revert_map().iter() {
            let Some(old) = old.as_ref().filter(|r| r.status.is_pending()) else {
                continue;
            };
            let key = (old.network, old.revision);
            if priced(&key) {
                let amount = match &inbound.current().get(id).ok_or_else(mismatch)?.status {
                    Inbound::Pending(_) => continue,
                    Inbound::Released(v) | Inbound::Stranded(v) => v.payout,
                    Inbound::Bounced(v) => v.payout,
                };
                debit(key, amount)?;
            }
        }
        for (id, old) in outbound.revert_map().iter() {
            let Some(old) = old.as_ref().filter(|r| r.status.is_refund_pending()) else {
                continue;
            };
            let key = (old.network, old.revision);
            if !priced(&key) {
                continue;
            }
            let status = outbound.current().get(id).ok_or_else(mismatch)?.status;
            if status.is_refund_pending() {
                continue;
            }
            let window = risk
                .current()
                .get(&risk_key(key.0, key.1))
                .and_then(|row| row.proof_window)
                .ok_or_else(mismatch)?;
            // Refund records retain the face, never the amount paid. Round each
            // independent debit before adding, exactly as settle::refund does.
            let amount = match window.refund_shortfall {
                None => old.amount,
                Some(rate) => iroha_sccp::v1::reconciliation::payout(
                    rate.backing,
                    rate.denominator,
                    old.amount,
                    rate.backing,
                )
                .ok_or_else(mismatch)?,
            };
            match status {
                Outbound::Stranded(_) => {}
                Outbound::Refunded(_) if amount > 0 => {}
                _ => return Err(mismatch()),
            }
            debit(key, amount)?;
        }
        for (key, record) in records.current().iter() {
            let Some(rate) = record.rho else { continue };
            let id = risk_key(key.0, key.1);
            let previous = records.get_before_block(key).ok_or_else(mismatch)?;
            let row = risk.current().get(&id).ok_or_else(mismatch)?;
            let backing = routes
                .get_before_block(&key.0)
                .and_then(|r| r.revisions.get(&key.1))
                .ok_or_else(mismatch)?
                .liability;
            if previous.rho.is_none() {
                let prior = risk.get_before_block(&id).ok_or_else(mismatch)?;
                let burns = prior.pending_inbound_amount;
                let priority = refunds.get_before_block(key).copied().unwrap_or(0);
                let expected = Rate {
                    backing: backing.saturating_sub(priority).min(burns),
                    denominator: burns.max(1),
                };
                // A fresh cut or a client revision change restarts grace. A
                // successful close keeps the existing cut and due time intact.
                let mut window = prior.proof_window.ok_or_else(mismatch)?;
                window.refund_shortfall = (backing < priority).then_some(Rate {
                    backing,
                    denominator: priority,
                });
                if rate != expected
                    || row.proof_window != Some(window)
                    || record.closes_at_ms != previous.closes_at_ms
                    || record.forged_supply != previous.forged_supply
                {
                    return Err(mismatch());
                }
            }
            let paid = block.get(key).copied().unwrap_or(0);
            let remaining = backing.checked_sub(paid).ok_or_else(mismatch)?;
            // The last discharge moves all residuals, including rounding dust,
            // to the route reserve. Its separate governance releases can occur
            // in this same block, so only compare this revision's liability.
            let drained = row.pending_inbound_amount == 0 && refunds.current().get(key).is_none();
            let expected = if drained { 0 } else { remaining };
            if routes
                .current()
                .get(&key.0)
                .and_then(|r| r.revisions.get(&key.1))
                .is_none_or(|r| r.liability != expected)
            {
                return Err(mismatch());
            }
        }
        Ok(())
    })
    .map_err(|error| match error {
        mv::storage::AdmittedBlockError::Admission(original) => original.into(),
        mv::storage::AdmittedBlockError::Callback(original) => original,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::{authority, sample_route};
    use iroha_data_model::sccp::{
        inbound::{SccpInboundSettledV1, SccpPendingReasonV1, SccpSourceLocatorV1},
        light_client::SccpLcPointV1,
        native::SccpQuarantineV1,
        outbound::{SccpStatusHeightV1, SccpVoidKindV1, SccpVoidStatusV1},
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1 as GRACE,
        registry::SccpRouteActivationV1,
        risk::SccpProofWindowV1,
    };

    const KEY: Key = (SccpNetworkV1::EthereumMainnet, 1);
    const PENDING: Inbound = Inbound::pending(SccpPendingReasonV1::Held);
    const VOID: Outbound = Outbound::Voided(SccpVoidStatusV1 {
        kind: SccpVoidKindV1::Expired,
        proven_at_height: 2,
        refund_pending: Some(SccpPendingReasonV1::Held),
    });

    fn quarantined(liability: u128) -> SccpRouteV1 {
        let mut route = sample_route(KEY.0);
        let revision = route.revisions.get_mut(&KEY.1).unwrap();
        revision.ever_activated = true;
        revision.activation = SccpRouteActivationV1::InboundOnly;
        revision.quarantine = Some(SccpQuarantineV1 {
            since_height: 2,
            certificate_id: [8; 32],
        });
        revision.liability = liability;
        route
    }

    fn burn(status: Inbound) -> SccpInboundRecordV1 {
        SccpInboundRecordV1 {
            network: KEY.0,
            revision: KEY.1,
            payload: Vec::new(),
            source_locator: SccpSourceLocatorV1 {
                source_height: 1,
                block_hash: [1; 32],
                index_in_block: 0,
            },
            proven_at_height: 1,
            fee_due: 0,
            status,
        }
    }

    fn transfer(nonce: u8, amount: u128, status: Outbound) -> SccpOutboundMessageRecordV1 {
        SccpOutboundMessageRecordV1 {
            network: KEY.0,
            revision: KEY.1,
            nonce: u64::from(nonce),
            height: 1,
            commitment_index: u32::from(nonce),
            deadline_ms: 1,
            sender: authority(1),
            amount,
            payload: Vec::new(),
            leaf: [0; 32],
            status,
        }
    }

    fn check(world: &mut WorldData, budget: &AllocationBudget) -> Result<(), SccpRestoreError> {
        validate_pricing(
            &mut world.sccp_reconciliations,
            &mut world.sccp_risk,
            &mut world.sccp_routes,
            &mut world.sccp_pending_refund_amount,
            &mut world.sccp_inbound_messages,
            &mut world.sccp_outbound_messages,
            budget,
        )
    }

    #[test]
    fn held_backing_can_only_grow_within_an_open_populations_face() {
        // A window can open and receive a contribution in the same block.
        // Backing can already exceed enrolled face when quarantine begins.
        for (open, after, burns, refunds, valid) in [
            (false, 5, 0, 0, true),
            (false, 6, 4, 3, false),
            (true, 4, 4, 3, false),
            (true, 5, 0, 0, true),
            (true, 7, 4, 3, true),
            (true, 8, 4, 3, false),
            (true, 7, 0, 7, true),
            (true, 7, u128::MAX, 1, true),
        ] {
            let mut world = World::default();
            let mut block = world.block();
            block.sccp_routes.insert(KEY.0, quarantined(5));
            block.commit();
            let mut block = world.block();
            block.sccp_routes.insert(KEY.0, quarantined(after));
            if open {
                block
                    .sccp_reconciliations
                    .try_insert_admitted(
                        KEY,
                        SccpReconciliationStateV1 {
                            opened_at_ms: 1,
                            closes_at_ms: 1 + GRACE,
                            forged_supply: 0,
                            rho: None,
                            settled_face: 0,
                        },
                    )
                    .unwrap();
            }
            if burns > 0 {
                block.sccp_risk.insert(
                    risk_key(KEY.0, KEY.1),
                    SccpRiskV1 {
                        pending_inbound_amount: burns,
                        ..Default::default()
                    },
                );
            }
            if refunds > 0 {
                block
                    .sccp_pending_refund_amount
                    .try_insert_admitted(KEY, refunds)
                    .unwrap();
            }
            block.commit();
            assert_eq!(
                check(&mut world, &AllocationBudget::new(0)).is_ok(),
                valid,
                "open={open}, after={after}, burns={burns}, refunds={refunds}"
            );
        }
    }

    #[test]
    fn held_claims_cannot_settle_even_when_aggregate_backing_is_unchanged() {
        let paid = Inbound::Released(SccpInboundSettledV1 {
            height: 3,
            payout: 1,
        });
        let refunded = Outbound::Refunded(SccpStatusHeightV1 { height: 3 });
        let stranded = Outbound::Stranded(SccpStatusHeightV1 { height: 3 });
        for (prior_burn, current_burn, prior_transfer, current_transfer, valid) in [
            (None, PENDING, Outbound::Recorded, VOID, true),
            (Some(paid), paid, refunded, refunded, true),
            (None, paid, VOID, VOID, false),
            (Some(PENDING), paid, VOID, VOID, false),
            (Some(PENDING), PENDING, Outbound::Recorded, refunded, false),
            (Some(PENDING), PENDING, VOID, stranded, false),
        ] {
            let mut world = World::default();
            let mut block = world.block();
            block.sccp_routes.insert(KEY.0, quarantined(5));
            if let Some(status) = prior_burn {
                block.sccp_inbound_messages.insert([2; 32], burn(status));
            }
            block
                .sccp_outbound_messages
                .insert([1; 32], transfer(1, 3, prior_transfer));
            block.commit();
            let mut block = world.block();
            block
                .sccp_inbound_messages
                .insert([2; 32], burn(current_burn));
            block
                .sccp_outbound_messages
                .insert([1; 32], transfer(1, 3, current_transfer));
            block.commit();
            assert_eq!(
                check(&mut world, &AllocationBudget::new(0)).is_ok(),
                valid,
                "{prior_burn:?} -> {current_burn:?}, {prior_transfer:?} -> {current_transfer:?}"
            );
        }
    }

    #[test]
    fn replay_prices_the_original_pools_and_debits_each_terminal_claim_once() {
        let key = KEY;
        let id = risk_key(key.0, key.1);
        let height = SccpStatusHeightV1 { height: 3 };
        // Eight units cover a three-unit refund and five of ten burn units.
        // Paying the refund and a burn of three leaves four units backing seven.
        // In the shortfall cases, paying refunds of one and three separately
        // at 5/10 costs one unit. Pricing the combined four would cost two.
        for (shortfall, closing, remaining, corrupt) in [
            (false, true, 4, None),
            (false, true, 5, Some("liability")),
            (false, true, 4, Some("burn rate")),
            (true, true, 4, None),
            (true, true, 4, Some("refund rate")),
            (true, true, 4, Some("missing cut")),
            (true, false, 4, None),
            (true, false, 3, Some("aggregate rounding")),
            (true, false, 4, Some("zero credit")),
        ] {
            let mut world = World::default();
            let mut route = quarantined(0);
            let mut window = SccpProofWindowV1 {
                source: SccpLcPointV1 {
                    source_height: 1,
                    block_hash: [1; 32],
                    source_time_ms: 1 + GRACE,
                },
                light_client_revision: 1,
                start_lc: 1,
                window_ms: GRACE,
                refund_shortfall: None,
            };
            let mut burn = burn(PENDING);
            for before in [true, false] {
                let mut block = world.block();
                let priced = !before || !closing;
                let burns = if shortfall {
                    0
                } else if before {
                    10
                } else {
                    7
                };
                let liability = if !before {
                    remaining
                } else if shortfall {
                    5
                } else {
                    8
                };
                route.revisions.get_mut(&1).unwrap().liability = liability;
                block.sccp_routes.insert(key.0, route.clone());
                if priced && shortfall {
                    window.refund_shortfall = Some(Rate {
                        backing: 5,
                        denominator: if corrupt == Some("refund rate") {
                            11
                        } else {
                            10
                        },
                    });
                }
                block.sccp_risk.insert(
                    id,
                    SccpRiskV1 {
                        pending_inbound_amount: burns,
                        proof_window: (!(before && corrupt == Some("missing cut")))
                            .then_some(window),
                        ..Default::default()
                    },
                );
                let rate = if shortfall {
                    Rate {
                        backing: 0,
                        denominator: 1,
                    }
                } else {
                    Rate {
                        backing: if corrupt == Some("burn rate") { 4 } else { 5 },
                        denominator: 10,
                    }
                };
                block
                    .sccp_reconciliations
                    .try_insert_admitted(
                        key,
                        SccpReconciliationStateV1 {
                            opened_at_ms: 1,
                            closes_at_ms: 1 + 2 * GRACE,
                            forged_supply: 0,
                            rho: priced.then_some(rate),
                            settled_face: if !shortfall && !before { 3 } else { 0 },
                        },
                    )
                    .unwrap();
                if !shortfall {
                    if !before {
                        burn.status = Inbound::Released(SccpInboundSettledV1 {
                            height: 3,
                            payout: 1,
                        });
                    }
                    block.sccp_inbound_messages.insert([4; 32], burn.clone());
                }
                let mut pending = 0;
                for (nonce, amount) in
                    [(0_u8, 3), (1, 1), (2, 6)]
                        .into_iter()
                        .take(if shortfall { 3 } else { 1 })
                {
                    let status = if before || nonce == 2 {
                        pending += amount;
                        VOID
                    } else if nonce == 1 && corrupt != Some("zero credit") {
                        Outbound::Stranded(height)
                    } else {
                        Outbound::Refunded(height)
                    };
                    block
                        .sccp_outbound_messages
                        .insert([nonce; 32], transfer(nonce, amount, status));
                }
                if pending > 0 {
                    block
                        .sccp_pending_refund_amount
                        .try_insert_admitted(key, pending)
                        .unwrap();
                } else {
                    block
                        .sccp_pending_refund_amount
                        .try_remove_admitted(key)
                        .unwrap();
                }
                block.commit();
            }
            let budget = world.sccp_committee_generations.allocation_budget().clone();
            assert_eq!(
                check(&mut world, &budget).is_ok(),
                corrupt.is_none(),
                "{corrupt:?}"
            );
            if corrupt.is_none() {
                assert!(matches!(
                    check(&mut world, &AllocationBudget::new(0)),
                    Err(SccpRestoreError::Storage(
                        mv::storage::AdmittedStorageError::Allocation(_)
                    ))
                ));
                world.block().commit();
                check(&mut world, &budget).expect("an idle block never charges again");
                if shortfall {
                    // The last six units cost three. The remaining unit of dust
                    // goes to the route reserve in the same block.
                    let mut block = world.block();
                    let mut last = block.sccp_outbound_messages.get(&[2; 32]).unwrap().clone();
                    last.status = Outbound::Refunded(SccpStatusHeightV1 { height: 5 });
                    block.sccp_outbound_messages.insert([2; 32], last);
                    block
                        .sccp_pending_refund_amount
                        .try_remove_admitted(key)
                        .unwrap();
                    route.revisions.get_mut(&1).unwrap().liability = 0;
                    route.stranded += 1;
                    block.sccp_routes.insert(key.0, route);
                    block.commit();
                    check(&mut world, &budget).expect("the last discharge drains all backing");
                }
            }
        }
    }
}
