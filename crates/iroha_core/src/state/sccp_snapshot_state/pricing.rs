//! Replay the rank-three close and the subsequent liability debits (§4.10 R3–R5).

use super::*;
use crate::smartcontracts::isi::sccp::reconciliation_store::{Key, Records, Refunds};
use iroha_data_model::sccp::{
    inbound::SccpInboundStatusV1 as Inbound,
    outbound::SccpOutboundStatusV1 as Outbound,
    reconciliation::SccpReconciliationRatioV1 as Rate,
    risk::{SccpRiskV1, risk_key},
};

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
    if !records.current().iter().any(|(_, r)| r.rho.is_some()) {
        return Ok(());
    }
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
        outbound::{SccpStatusHeightV1, SccpVoidKindV1, SccpVoidStatusV1},
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1 as GRACE,
        reconciliation::SccpReconciliationStateV1,
        risk::SccpProofWindowV1,
    };

    #[test]
    fn replay_prices_the_original_pools_and_debits_each_terminal_claim_once() {
        let key = (SccpNetworkV1::EthereumMainnet, 1);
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
            let mut route = sample_route(key.0);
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
            let mut burn = SccpInboundRecordV1 {
                network: key.0,
                revision: key.1,
                payload: Vec::new(),
                source_locator: SccpSourceLocatorV1 {
                    source_height: 1,
                    block_hash: [1; 32],
                    index_in_block: 0,
                },
                proven_at_height: 1,
                fee_due: 0,
                status: Inbound::pending(SccpPendingReasonV1::Held),
            };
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
                        Outbound::Voided(SccpVoidStatusV1 {
                            kind: SccpVoidKindV1::Expired,
                            proven_at_height: 2,
                            refund_pending: Some(SccpPendingReasonV1::Held),
                        })
                    } else if nonce == 1 && corrupt != Some("zero credit") {
                        Outbound::Stranded(height)
                    } else {
                        Outbound::Refunded(height)
                    };
                    block.sccp_outbound_messages.insert(
                        [nonce; 32],
                        SccpOutboundMessageRecordV1 {
                            network: key.0,
                            revision: key.1,
                            nonce: u64::from(nonce),
                            height: 1,
                            commitment_index: u32::from(nonce),
                            deadline_ms: 1,
                            sender: authority(1),
                            amount,
                            payload: Vec::new(),
                            leaf: [0; 32],
                            status,
                        },
                    );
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
            let check = |world: &mut WorldData, budget: &AllocationBudget| {
                validate_pricing(
                    &mut world.sccp_reconciliations,
                    &mut world.sccp_risk,
                    &mut world.sccp_routes,
                    &mut world.sccp_pending_refund_amount,
                    &mut world.sccp_inbound_messages,
                    &mut world.sccp_outbound_messages,
                    budget,
                )
            };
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
