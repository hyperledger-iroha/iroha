//! Bind a newly selected reconciliation source or price to the G2a parent (§4.7.2, R2).
//! A later client or parameter enactment in the same block cannot speak for that parent.

use super::*;
use crate::smartcontracts::isi::sccp::reconciliation_store::Records;
use iroha_data_model::sccp::risk::{SccpRiskV1, risk_key};

/// Window shape, source immutability and clock bounds are checked separately.
/// Here only pinning, rebinding and first pricing require a usable parent
/// source. Waiting on a frozen client is a legitimate open-window state.
pub(super) fn validate(
    records: &mut Records,
    risk: &mut Storage<u64, SccpRiskV1>,
    clients: &mut Storage<SccpNetworkV1, SccpLightClientV1>,
    checkpoints: &mut Storage<(SccpNetworkV1, u64), SccpLcCheckpointV1>,
    parameters: &Cell<Option<SccpParametersV1>>,
) -> Result<(), SccpRestoreError> {
    let mismatch = || {
        invalid(
            "sccp_risk",
            "reconciliation source differs from the parent verifier or grace policy",
        )
    };
    let records = records.history();
    let risk = risk.history();
    let clients = clients.history();
    let checkpoints = checkpoints.history();
    let current = parameters.view();
    let undo = parameters.predecessor_view();
    let parameters = undo.get().as_ref().unwrap_or_else(|| current.get());
    for (&key, record) in records.current().iter() {
        let id = risk_key(key.0, key.1);
        let Some(window) = risk.current().get(&id).and_then(|r| r.proof_window) else {
            continue;
        };
        let prior = risk.get_before_block(&id).and_then(|r| r.proof_window);
        let previous = records.get_before_block(&key);
        let closing = record.rho.is_some() && previous.is_none_or(|r| r.rho.is_none());
        if !closing
            && prior.is_some_and(|w| w.light_client_revision == window.light_client_revision)
        {
            continue;
        }
        if previous.is_none_or(|r| r.rho.is_some()) {
            return Err(mismatch().into());
        }
        let client = clients
            .get_before_block(&key.0.source_chain())
            .filter(|c| !c.is_frozen())
            .ok_or_else(mismatch)?;
        let head = client.head.latest_finalized;
        let cut = window.source;
        if prior.is_none() {
            // The very first cut is the exact then-finalized head. Neither a
            // historical checkpoint nor a freshly installed verifier suffices.
            if closing
                || head != cut
                || parameters
                    .as_ref()
                    .is_none_or(|p| p.forgery_evidence_grace_ms != window.window_ms)
            {
                return Err(mismatch().into());
            }
        } else if head != cut
            && (head.source_height <= cut.source_height || head.source_time_ms < cut.source_time_ms)
        {
            return Err(mismatch().into());
        }
        // A higher head does not supersede a conflicting retained checkpoint.
        // An expired checkpoint (and TON's absent EVM table) is allowed.
        if checkpoints
            .get_before_block(&(key.0, cut.source_height))
            .is_some_and(|point| {
                point.data.source_height != cut.source_height
                    || point.data.block_hash != cut.block_hash
                    || point.data.source_time_ms != cut.source_time_ms
            })
        {
            return Err(mismatch().into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sccp::{
        light_client::{
            SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcFreezeReasonV1, SccpLcHeadV1,
            SccpLcParliamentFreezeV1, SccpLcPointV1, SccpLightClientParamsV1,
        },
        reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
        risk::SccpProofWindowV1,
    };

    #[test]
    fn only_the_parent_can_supply_the_initial_cut_rebind_or_price() {
        use SccpNetworkV1::EthereumMainnet as NET;
        let parameters = SccpParametersV1::taira_default();
        let grace = parameters.forgery_evidence_grace_ms;
        let key = (NET, 1);
        let id = risk_key(NET, 1);
        let cut = SccpLcPointV1 {
            source_height: 42,
            source_time_ms: grace + 1,
            block_hash: [3; 32],
        };
        let advanced = SccpLcPointV1 {
            source_height: 43,
            block_hash: [7; 32],
            ..cut
        };
        let freeze = SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
            proposal_id: [1; 32],
        });
        let client = |point, frozen| SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(NET).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 1,
                latest_finalized: point,
                last_progress_taira_ms: grace + 1,
            },
            frozen,
            state_hash: [9; 32],
        };
        let window = SccpProofWindowV1 {
            source: cut,
            light_client_revision: 1,
            start_lc: 1,
            window_ms: grace,
            refund_shortfall: None,
        };
        let open = SccpReconciliationStateV1 {
            opened_at_ms: 1,
            closes_at_ms: grace * 2 + 1,
            forged_supply: 0,
            rho: None,
            settled_face: 0,
        };
        for (case, valid) in [
            ("pin", true),
            ("no undo", true),
            ("old head", false),
            ("prior freeze", false),
            ("short grace", false),
            ("new record", false),
            ("rebind", true),
            ("conflict", false),
            ("behind", false),
            ("clock", false),
            ("same height", false),
            ("close", true),
            ("close frozen", false),
            ("restart", true),
            ("historical", true),
        ] {
            let first = matches!(
                case,
                "pin" | "no undo" | "old head" | "prior freeze" | "short grace" | "new record"
            );
            let closing = matches!(case, "close" | "close frozen" | "historical");
            let frozen = matches!(
                case,
                "prior freeze" | "close frozen" | "restart" | "historical"
            );
            let prior = match case {
                "old head" => advanced,
                "behind" => SccpLcPointV1 {
                    source_height: 41,
                    ..cut
                },
                "clock" => SccpLcPointV1 {
                    source_time_ms: grace,
                    ..advanced
                },
                "same height" => SccpLcPointV1 {
                    block_hash: [8; 32],
                    ..cut
                },
                _ if first => cut,
                _ => advanced,
            };
            let priced = SccpReconciliationStateV1 {
                rho: Some(SccpReconciliationRatioV1 {
                    backing: 0,
                    denominator: 1,
                }),
                ..open
            };
            let mut records = Records::try_new_admitted(AllocationBudget::new(1 << 20)).unwrap();
            for record in [
                (case != "new record").then_some(if case == "historical" { priced } else { open }),
                Some(if closing { priced } else { open }),
            ] {
                records
                    .try_with_admitted_block(|b| {
                        if let Some(r) = record {
                            b.try_insert_admitted(key, r).unwrap();
                        }
                        Ok::<(), ()>(())
                    })
                    .unwrap();
            }
            let mut risk = Storage::new();
            if !first {
                risk.insert(
                    id,
                    SccpRiskV1 {
                        proof_window: Some(window),
                        ..SccpRiskV1::default()
                    },
                );
            }
            let mut next = window;
            if !first && !closing {
                next.start_lc += 1;
                if case != "restart" {
                    next.light_client_revision += 1;
                }
            }
            let mut block = risk.block();
            block.insert(
                id,
                SccpRiskV1 {
                    proof_window: Some(next),
                    ..SccpRiskV1::default()
                },
            );
            block.commit();
            let mut clients = Storage::new();
            clients.insert(NET, client(prior, frozen.then_some(freeze)));
            let mut block = clients.block();
            // G3 can install a different verifier after this decision.
            block.insert(NET, client(cut, (!frozen).then_some(freeze)));
            block.commit();
            let mut checkpoints = Storage::new();
            if case == "conflict" {
                checkpoints.insert(
                    (NET, 42),
                    SccpLcCheckpointV1 {
                        data: SccpLcCheckpointDataV1 {
                            source_height: 42,
                            block_hash: [6; 32],
                            source_time_ms: cut.source_time_ms,
                            state_root: Some([1; 32]),
                            receipts_or_tx_root: [2; 32],
                        },
                        recorded_at_taira_ms: grace + 1,
                        origin: SccpLcCheckpointOriginV1::Advance,
                    },
                );
                let mut block = checkpoints.block();
                block.remove((NET, 42));
                block.commit();
            }
            let mut parent = parameters;
            if case == "short grace" || !first {
                parent.forgery_evidence_grace_ms += 1;
            }
            let params = Cell::new(Some(parent));
            if case != "no undo" {
                let mut block = params.block();
                *block.get_mut() = Some(parameters);
                block.commit();
            }
            assert_eq!(
                validate(
                    &mut records,
                    &mut risk,
                    &mut clients,
                    &mut checkpoints,
                    &params
                )
                .is_ok(),
                valid,
                "{case}"
            );
        }
    }
}
