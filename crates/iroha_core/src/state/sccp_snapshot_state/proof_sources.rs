//! Bind a newly selected reconciliation source or price to the G2a parent (§4.7.2, R2).
//! A later client or parameter enactment in the same block cannot speak for that parent.

use super::*;
use crate::smartcontracts::isi::sccp::{reconciliation_store::Records, store::recovery_key};
use iroha_data_model::sccp::{
    light_client::SccpLcPointV1,
    risk::{SccpRiskV1, risk_key},
};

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
        let chain = key.0.source_chain();
        let client = clients
            .get_before_block(&chain)
            .filter(|c| !c.is_frozen())
            .ok_or_else(mismatch)?;
        let head = client.head.latest_finalized;
        let cut = window.source;
        let retained =
            |cut: SccpLcPointV1| checkpoints.get_before_block(&(chain, cut.source_height));
        if let Some(old) = prior.filter(|old| old.source != cut) {
            // A later verifier revision moves the cut to its own head, and only when it
            // contradicts the cut it found.
            if closing
                || head != cut
                || !crate::smartcontracts::isi::sccp::reconciliation::contradicts(
                    old.source,
                    head,
                    retained(old.source),
                )
            {
                return Err(mismatch().into());
            }
            continue;
        }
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
        if retained(cut).is_some_and(|point| {
            point.data.source_height != cut.source_height
                || point.data.block_hash != cut.block_hash
                || point.data.source_time_ms != cut.source_time_ms
        }) {
            return Err(mismatch().into());
        }
    }
    Ok(())
}

/// A verified height never falls, except to the head of the client that Parliament installed for
/// the route's source chain in place of a frozen one in this block
/// (`reconciliation::forget_unvetted_heights`).
pub(super) fn validate_heights(
    risk: &mut Storage<u64, SccpRiskV1>,
    clients: &mut Storage<SccpNetworkV1, SccpLightClientV1>,
    strides: &mut Storage<(SccpNetworkV1, u64), u64>,
    governance: &mut Storage<SccpGovernanceSubjectV1, u64>,
) -> Result<(), SccpRestoreError> {
    let risk = risk.history();
    let clients = clients.history();
    let strides = strides.history();
    let governance = governance.history();
    let floor = |chain: SccpNetworkV1| {
        let subject = SccpGovernanceSubjectV1::LightClient(chain);
        let (old, new) = (
            clients.get_before_block(&chain)?,
            clients.current().get(&chain)?,
        );
        // A freeze alone replaces nothing, also when it and a replacement share the block.
        let replaced = governance.current().get(&subject) != governance.get_before_block(&subject)
            && old != new
            && (old.is_frozen() || old.head != new.head);
        // The replacement stays frozen, with its head, until the block's last step. Only one
        // that takes over after a finished purge can advance, and prove heights, in the block.
        let advancing = strides.get_before_block(&recovery_key(chain)) == Some(&0);
        replaced.then_some(if advancing {
            0
        } else {
            new.head.latest_finalized.source_height
        })
    };
    for (&encoded, old) in risk.revert_map().iter() {
        let old = old.map_or(0, |row| row.latest_verified_height);
        let new = risk
            .current()
            .get(&encoded)
            .map_or(0, |row| row.latest_verified_height);
        if new < old {
            let (network, _) = deployment_key(encoded)?;
            if floor(network.source_chain()).is_none_or(|floor| new < floor) {
                return Err(invalid(
                    "sccp_risk",
                    "a verified source height fell without a replaced light client",
                )
                .into());
            }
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
    fn a_verified_height_falls_only_to_the_head_of_a_replacing_client() {
        // A route's heights follow the client of its chain, which another route may name.
        for route in [
            SccpNetworkV1::EthereumMainnet,
            SccpNetworkV1::TonTestnet,
            SccpNetworkV1::TonTestnetKusd,
            SccpNetworkV1::SolanaTestnet,
            SccpNetworkV1::EthereumSepolia,
        ] {
            check_verified_heights(route);
        }
    }

    fn check_verified_heights(route: SccpNetworkV1) {
        let chain = route.source_chain();
        let id = risk_key(route, 1);
        let freeze = Some(SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
            proposal_id: [1; 32],
        }));
        let client = |height, frozen| SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(chain).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 1,
                latest_finalized: SccpLcPointV1 {
                    source_height: height,
                    source_time_ms: 1,
                    block_hash: [3; 32],
                },
                last_progress_taira_ms: 1,
            },
            frozen,
            state_hash: [u8::from(frozen.is_some()); 32],
        };
        let live = client(800, None);
        let frozen = client(800, freeze);
        // The network, its other revision and the enactment vary; the height was 900.
        for (case, before, after, governed, marker, height, valid) in [
            ("grew", live, client(950, None), false, None, 950, true),
            ("kept", frozen, frozen, false, None, 900, true),
            ("fell alone", live, live, false, None, 700, false),
            ("staged", frozen, client(700, freeze), true, None, 700, true),
            (
                "below the head",
                frozen,
                client(700, freeze),
                true,
                None,
                699,
                false,
            ),
            (
                "finished at once",
                frozen,
                client(700, None),
                true,
                None,
                700,
                true,
            ),
            (
                "not enacted",
                frozen,
                client(700, freeze),
                false,
                None,
                700,
                false,
            ),
            ("only frozen", live, frozen, true, None, 800, false),
            (
                "frozen and staged",
                live,
                client(700, freeze),
                true,
                None,
                700,
                true,
            ),
            ("same client", frozen, frozen, true, None, 800, false),
            // The next replacement after an expired one goes live before the transactions.
            (
                "advanced",
                frozen,
                client(760, None),
                true,
                Some(0),
                720,
                true,
            ),
            (
                "purging",
                frozen,
                client(760, None),
                true,
                Some(9),
                720,
                false,
            ),
        ] {
            let mut risk = Storage::new();
            risk.insert(
                id,
                SccpRiskV1 {
                    latest_verified_height: 900,
                    ..SccpRiskV1::default()
                },
            );
            let mut block = risk.block();
            block.insert(
                id,
                SccpRiskV1 {
                    latest_verified_height: height,
                    ..SccpRiskV1::default()
                },
            );
            block.commit();
            let mut clients = Storage::new();
            clients.insert(chain, before);
            let mut block = clients.block();
            block.insert(chain, after);
            block.commit();
            let mut strides = Storage::new();
            if let Some(marker) = marker {
                strides.insert(recovery_key(chain), marker);
            }
            let mut block = strides.block();
            block.remove(recovery_key(chain));
            block.commit();
            let mut governance = Storage::new();
            let mut block = governance.block();
            if governed {
                block.insert(SccpGovernanceSubjectV1::LightClient(chain), 1);
            }
            block.commit();
            assert_eq!(
                validate_heights(&mut risk, &mut clients, &mut strides, &mut governance).is_ok(),
                valid,
                "{case} on {route:?}"
            );
        }
        let mut risk = Storage::new();
        risk.insert(
            id,
            SccpRiskV1 {
                latest_verified_height: 900,
                ..SccpRiskV1::default()
            },
        );
        let mut block = risk.block();
        block.remove(id);
        block.commit();
        let empty = (
            &mut Storage::new(),
            &mut Storage::new(),
            &mut Storage::new(),
        );
        assert!(
            validate_heights(&mut risk, empty.0, empty.1, empty.2).is_err(),
            "a revision with proofs cannot disappear"
        );
    }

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
            ("moved", true),
            ("moved clock", true),
            ("moved fork", true),
            ("moved agreeing", false),
            ("moved elsewhere", false),
            ("moved and closed", false),
        ] {
            let first = matches!(
                case,
                "pin" | "no undo" | "old head" | "prior freeze" | "short grace" | "new record"
            );
            let moved = case.starts_with("moved");
            let closing = matches!(
                case,
                "close" | "close frozen" | "historical" | "moved and closed"
            );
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
                // The replacement is behind the cut that a discarded client pinned.
                "moved clock" | "moved elsewhere" | "moved and closed" => SccpLcPointV1 {
                    source_height: 41,
                    source_time_ms: cut.source_time_ms + 1,
                    ..cut
                },
                "same height" | "moved" => SccpLcPointV1 {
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
            if moved {
                next.source = prior;
                if case == "moved elsewhere" {
                    next.source.source_height -= 1;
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
            if matches!(case, "conflict" | "moved fork") {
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
