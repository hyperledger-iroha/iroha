//! Reconciliation window boundaries and authenticated finalized-event binding.

use super::*;
use crate::smartcontracts::isi::sccp::test_support::{blank_state, header, sample_route};
use iroha_data_model::sccp::{
    governance::SccpGovernanceSubjectV1, native::SccpQuarantineV1, params::SccpParametersV1,
    risk::SccpRiskV1,
};
use iroha_sccp::light_client::proof::SccpSourceEmitterV1;

const ETH: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

#[test]
fn forged_mint_requires_exact_registered_event_and_payload_binding() {
    let route = sample_route(ETH);
    let deployment = &route.revisions[&1].deployment;
    let iroha_data_model::sccp::deployment::SccpDeploymentV1::Evm(evm) = deployment else {
        panic!("EVM fixture");
    };
    let emitter = SccpSourceEmitterV1::Evm(evm.address);
    assert!(
        bind_finalization(
            deployment,
            &emitter,
            ([1; 32], 7, 100),
            ([1; 32], 7, Some(100))
        )
        .is_ok()
    );
    assert!(
        bind_finalization(
            deployment,
            &emitter,
            ([1; 32], 7, 100),
            ([2; 32], 7, Some(100))
        )
        .is_err(),
        "a different payload id must not count forged supply"
    );
    assert!(
        bind_finalization(
            deployment,
            &emitter,
            ([1; 32], 7, 100),
            ([1; 32], 8, Some(100))
        )
        .is_err()
    );
    assert!(
        bind_finalization(
            deployment,
            &emitter,
            ([1; 32], 7, 100),
            ([1; 32], 7, Some(101))
        )
        .is_err()
    );
    assert!(
        bind_finalization(
            deployment,
            &SccpSourceEmitterV1::Evm([99; 20]),
            ([1; 32], 7, 100),
            ([1; 32], 7, Some(100))
        )
        .is_err()
    );
}

fn source(source_height: u64) -> SccpLcPointV1 {
    SccpLcPointV1 {
        source_height,
        block_hash: [3; 32],
        source_time_ms: source_height,
    }
}

/// Model the finalized source prefix on a synthetic ETH deployment.
fn pin_source(
    stx: &mut StateTransaction<'_, '_>,
) -> (SccpReconciliationStateV1, SccpProofWindowV1) {
    use iroha_data_model::sccp::light_client::{
        SccpLcHeadV1, SccpLcPointV1, SccpLightClientParamsV1, SccpLightClientV1,
    };
    let now = stx.block_unix_timestamp_ms();
    let key = (ETH, 1);
    let mut record = *records::get(&*stx.world, &key).unwrap();
    record.opened_at_ms = 1;
    record.closes_at_ms = now;
    records::put(stx, key, record).unwrap();
    let client = SccpLightClientV1 {
        params: SccpLightClientParamsV1::defaults_for(ETH).unwrap(),
        head: SccpLcHeadV1 {
            latest_set_id: 1,
            latest_finalized: SccpLcPointV1 {
                source_height: 120,
                block_hash: [3; 32],
                source_time_ms: now,
            },
            last_progress_taira_ms: now,
        },
        frozen: None,
        state_hash: [2; 32],
    };
    store::light_clients::insert(stx, ETH, client).unwrap();
    store::set_governance_revision(stx, SccpGovernanceSubjectV1::LightClient(ETH), 1);
    assert!(end_one(stx, ETH, 1).unwrap());
    let window = risk::get(&*stx.world, key).proof_window.unwrap();
    assert_eq!(window.source.source_height, 120);
    assert!(!is_reconciled(&*stx.world, ETH, 1));
    check_cutoff(
        &*stx.world,
        key,
        window.source,
        now,
        &light_clients::WorldLightClientView(&*stx.world),
    )
    .unwrap();
    assert!(
        check_cutoff(
            &*stx.world,
            key,
            source(121),
            now,
            &light_clients::WorldLightClientView(&*stx.world)
        )
        .is_err()
    );
    (record, window)
}

/// Both transitions run the production rank-three code.
pub(in crate::smartcontracts::isi::sccp) fn close_with_source(stx: &mut StateTransaction<'_, '_>) {
    let key = (ETH, 1);
    let (record, window) = pin_source(stx);
    store::liability_clock::set(stx, window.start_lc + window.window_ms);
    records::put(stx, key, record).unwrap();
    assert!(end_one(stx, ETH, 1).unwrap());
    assert!(is_reconciled(&*stx.world, ETH, 1));
    assert!(
        check_cutoff(
            &*stx.world,
            key,
            window.source,
            stx.block_unix_timestamp_ms(),
            &light_clients::WorldLightClientView(&*stx.world)
        )
        .is_err()
    );
}

#[test]
fn positioned_empty_close_reserves_exact_backing_or_rolls_back_the_due_item() {
    use crate::{
        governance::parliament_anonymous::{
            pass::GovernancePassErrorV1, world_pass::GovernanceOwnerErrorV1,
        },
        smartcontracts::isi::sccp::{
            governance_clock::SccpPassOwnerV1,
            parliament_iface::{NoParliamentV1, run_governance_pass},
            test_support::{
                assert_escrow_invariant, authority, funded_route_state, install_value_route,
                xor_balance,
            },
        },
        state::StateBlockStartError,
    };

    let key = (ETH, 1);
    let payer = authority(1);
    for stale_count in [false, true] {
        let state = funded_route_state(&payer, 100);
        let mut block = state.block(header(500_000));
        let mut tx = block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(b"empty-close"));
        install_value_route(&mut tx, ETH, 1, SccpRouteActivationV1::InboundOnly, 100);
        escrow::lock(&mut tx, ETH, &payer, 17, [7; 32]).unwrap();
        let mut route = store::routes::get(&*tx.world, &ETH).unwrap().clone();
        route.stranded = 2;
        let revision = route.revisions.get_mut(&1).unwrap();
        revision.liability = 15;
        revision.quarantine = Some(SccpQuarantineV1 {
            certificate_id: [1; 32],
            since_height: 1,
        });
        store::routes::insert(&mut tx, ETH, route).unwrap();
        open(&mut tx, ETH, 1, 1).unwrap();
        let (due, window) = pin_source(&mut tx);
        store::liability_clock::set(&mut tx, window.start_lc + window.window_ms);
        records::put(&mut tx, key, due).unwrap();
        if stale_count {
            // No positive face remains. A stale count would silently skip the
            // residual booking after publishing the rate and removing the due key.
            store::set_pending_counts(&mut tx, key, (1, 0));
        }
        tx.apply();
        let mut owner = SccpPassOwnerV1::<()>::default();
        let result =
            run_governance_pass(&mut block, None::<NoParliamentV1>, &mut owner, |_| Ok(()));
        let route = store::routes::get(&block.world, &ETH).unwrap();
        let liability = route.revisions[&1].liability;
        assert_eq!(xor_balance(&block.world, &route.escrow), 17);
        assert_escrow_invariant(&block.world, "positioned reconciliation close");
        if stale_count {
            assert!(matches!(
                result,
                Err(GovernancePassErrorV1::Owner(GovernanceOwnerErrorV1::Foreign(
                    StateBlockStartError::Policy(reason)
                ))) if reason.contains("incorrect reconciliation close booking")
            ));
            assert_eq!((liability, route.stranded), (15, 2));
            assert_eq!(records::get(&block.world, &key), Some(&due));
            assert_eq!(
                records::earliest_due(&block.world, u64::MAX),
                Some((due.closes_at_ms, ETH, 1))
            );
        } else {
            assert_eq!(result.unwrap().processed, 1);
            assert_eq!((liability, route.stranded), (0, 17));
            assert!(is_reconciled(&block.world, ETH, 1));
            assert_eq!(records::earliest_due(&block.world, u64::MAX), None);
        }
    }
}

#[test]
fn ton_epoch_required_for_both_new_exposure_and_the_finalized_source_cut() {
    use iroha_data_model::sccp::{
        governance::SccpInitializeLightClientActionV1,
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
    };
    use iroha_sccp::{
        light_client::state::SccpLcConsensusSetRefV1, test_support::ton::SyntheticTonChainV1,
    };
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let network = SccpNetworkV1::TonMainnet;
    let key = (network, 1);
    let t0 = 1_790_000_000_u32;
    let mut block = state.block(header(u64::from(t0 + 60) / 4));
    let mut setup = block.transaction();
    store::parameters::set(&mut setup, Some(SccpParametersV1::taira_default()));
    light_clients::initialize(
        &mut setup,
        &SccpInitializeLightClientActionV1 {
            network,
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            bootstrap: SyntheticTonChainV1::new([0x51; 32]).bootstrap(100, 0, t0, t0 + 65_536),
        },
        [1; 32],
    )
    .unwrap();
    store::set_governance_revision(&mut setup, SccpGovernanceSubjectV1::LightClient(network), 1);
    let profiles = light_clients::executing_profiles(&mut setup).unwrap();
    let now = setup.block_unix_timestamp_ms();
    let due = SccpReconciliationStateV1 {
        opened_at_ms: u64::from(t0) * 1000 - SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        closes_at_ms: now,
        forged_supply: 0,
        rho: None,
        settled_face: 0,
    };
    records::put(&mut setup, key, due).unwrap();
    setup.apply();

    // Even with an authentic epoch, the outgoing profile cannot pin a
    // challenge period on behalf of the next verifier or an absent issuer.
    for revision in [0, 2] {
        let mut tx = block.transaction();
        store::set_governance_revision(
            &mut tx,
            SccpGovernanceSubjectV1::LightClient(network),
            revision,
        );
        if revision == 2 {
            let activation_height = tx.block_height() + 1;
            store::light_client_profiles::insert(
                &mut tx,
                (network, 2),
                iroha_data_model::sccp::light_client::SccpLcProfileActivationV1 {
                    activation_height,
                    profile_hash: [3; 32],
                    proposal_id: [4; 32],
                },
            )
            .unwrap();
        }
        assert!(end_one(&mut tx, network, 1).unwrap());
        assert_eq!(risk::get(&*tx.world, key).proof_window, None);
        assert_eq!(
            records::get(&*tx.world, &key).unwrap().closes_at_ms,
            now + SCCP_MIN_HEARTBEAT_MS_V1
        );
    }

    for missing in [true, false] {
        let mut tx = block.transaction();
        if missing {
            store::light_client_sets::remove(&mut tx, (network, 100)).unwrap();
        } else {
            light_clients::insert_consensus_set(
                &mut tx,
                network,
                SccpLcConsensusSetRefV1 {
                    set_id: 100,
                    valid_from_source_height: 101,
                    superseded_at_source_ms: None,
                    set_bytes: &[0x07],
                },
            )
            .unwrap();
        }
        assert!(!light_clients::is_usable(
            &*tx.world, &profiles, network, now
        ));
        let error = risk::check_new_exposure(&mut tx, network, 1).unwrap_err();
        assert!(error.to_string().contains("light client is not usable"));
        assert!(end_one(&mut tx, network, 1).unwrap());
        assert_eq!(risk::get(&*tx.world, key).proof_window, None);
        assert_eq!(
            records::get(&*tx.world, &key).unwrap().closes_at_ms,
            now + SCCP_MIN_HEARTBEAT_MS_V1
        );
        assert!(!tx.is_execution_deferred());
    }

    // Refusal while reading valid evidence must leave the original due item intact.
    for exposure in [false, true] {
        let mut tx = block.transaction();
        let budget = tx.execution_budget();
        let limit = budget.limit_bytes();
        let retained = budget.reserved_bytes();
        budget.set_limit_bytes(retained);
        let result = if exposure {
            risk::check_new_exposure(&mut tx, network, 1)
        } else {
            end_one(&mut tx, network, 1).map(drop)
        };
        budget.set_limit_bytes(limit);
        assert!(result.is_err());
        assert!(tx.is_execution_deferred());
        assert_eq!(budget.reserved_bytes(), retained);
        assert_eq!(records::get(&*tx.world, &key), Some(&due));
        assert_eq!(risk::get(&*tx.world, key).proof_window, None);
    }
    // Exercise the block-start owner as well as the instruction. Let the
    // World child open, then leave no credits for the epoch decoder.
    {
        use crate::{
            smartcontracts::isi::sccp::{
                governance_clock::SccpPassOwnerV1,
                parliament_iface::{ForeignPassOwnerV1, GovernancePassItemV1},
            },
            state::StateBlockStartError,
        };
        let budget = block.execution_budget();
        let limit = budget.limit_bytes();
        let child_limit = {
            let _child = block.try_transaction().unwrap();
            budget.reserved_bytes()
        };
        let mut owner = SccpPassOwnerV1::<()>::default();
        let item = GovernancePassItemV1::Reconciliation {
            due_ms: now,
            network,
            revision: 1,
        };
        let at = iroha_data_model::governance::GovernanceAnchorV1 {
            height: block._curr_block.height().get(),
            position: 0,
            timestamp_ms: now,
        };
        budget.set_limit_bytes(child_limit);
        let result = owner.apply(&mut block, item, at);
        budget.set_limit_bytes(limit);
        let Err(StateBlockStartError::ExecutionDeferred(original)) = result else {
            panic!("rank-three refused verifier must defer with its original owner: {result:?}");
        };
        assert!(matches!(
            original.allocation_refusal(),
            Some(iroha_allocation::AllocationRefusal::Capacity {
                reserved_bytes, limit_bytes, ..
            }) if *reserved_bytes == child_limit && *limit_bytes == child_limit
        ));
        assert!(owner.is_live(&block, item).unwrap());
        assert_eq!(records::get(&block.world, &key), Some(&due));
        assert_eq!(risk::get(&block.world, key).proof_window, None);
    }
    let mut retry = block.transaction();
    assert!(light_clients::is_usable(
        &*retry.world,
        &profiles,
        network,
        now
    ));
    assert!(end_one(&mut retry, network, 1).unwrap());
    let window = risk::get(&*retry.world, key).proof_window.unwrap();
    assert_eq!(window.source.source_height, 100);
    assert_eq!(window.light_client_revision, 1);
}

#[test]
fn catch_up_preserves_proven_heights_without_moving_the_target_ahead_of_the_client() {
    use iroha_data_model::sccp::light_client::{
        SccpLcHeadV1, SccpLightClientParamsV1, SccpLightClientV1,
    };
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    let now = stx.block_unix_timestamp_ms();
    let key = (ETH, 1);
    store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
    let mut route = sample_route(ETH);
    route.revisions.get_mut(&1).unwrap().quarantine = Some(SccpQuarantineV1 {
        certificate_id: [1; 32],
        since_height: 1,
    });
    store::routes::insert(&mut stx, ETH, route).unwrap();
    open(&mut stx, ETH, 1, 1).unwrap();
    accept_proof(&mut stx, key, source(120)).unwrap();
    let mut record = *records::get(&*stx.world, &key).unwrap();
    record.opened_at_ms = now - SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1;
    record.closes_at_ms = now;
    records::put(&mut stx, key, record).unwrap();
    let point = SccpLcPointV1 {
        source_height: 100,
        block_hash: [3; 32],
        source_time_ms: now,
    };
    store::light_clients::insert(
        &mut stx,
        ETH,
        SccpLightClientV1 {
            params: SccpLightClientParamsV1::defaults_for(ETH).unwrap(),
            head: SccpLcHeadV1 {
                latest_set_id: 1,
                latest_finalized: point,
                last_progress_taira_ms: now,
            },
            frozen: None,
            state_hash: [2; 32],
        },
    )
    .unwrap();
    store::set_governance_revision(&mut stx, SccpGovernanceSubjectV1::LightClient(ETH), 1);
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    assert_eq!(
        risk::get(&*stx.world, key).proof_window,
        None,
        "the installed client still lags an accepted proof"
    );
    check_cutoff(
        &*stx.world,
        key,
        source(121),
        now - 1,
        &light_clients::WorldLightClientView(&*stx.world),
    )
    .unwrap();
    let client = *store::light_clients::get(&*stx.world, &ETH).unwrap();
    let mut lagging = client;
    lagging.head.latest_finalized.source_time_ms = now - 1;
    store::light_clients::insert(&mut stx, ETH, lagging).unwrap();
    check_cutoff(
        &*stx.world,
        key,
        source(121),
        now,
        &light_clients::WorldLightClientView(&*stx.world),
    )
    .expect("source clock has not reached target");
    store::light_clients::insert(&mut stx, ETH, client).unwrap();
    accept_proof(&mut stx, key, source(119)).unwrap();
    accept_proof(&mut stx, key, source(120)).unwrap();
    let reason = accept_proof(&mut stx, key, source(121)).unwrap_err();
    assert!(reason.to_string().contains("SccpAdvanceRequired"));
    assert_eq!(risk::get(&*stx.world, key).latest_verified_height, 120);
    close_with_source(&mut stx);
}

#[test]
fn a_replaced_client_forgets_heights_on_every_route_of_its_chain_only() {
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    let chain = SccpNetworkV1::TonTestnet;
    for network in SCCP_ROUTE_NETWORKS_V1 {
        store::routes::insert(&mut stx, network, sample_route(network)).unwrap();
        let row = SccpRiskV1 {
            latest_verified_height: 900,
            ..SccpRiskV1::default()
        };
        risk::put(&mut stx, (network, 1), row).unwrap();
    }
    for (height, kept) in [(950, 900), (700, 700), (800, 700)] {
        forget_unvetted_heights(&mut stx, chain, source(height)).unwrap();
        for network in SCCP_ROUTE_NETWORKS_V1 {
            assert_eq!(
                risk::get(&*stx.world, (network, 1)).latest_verified_height,
                if network.source_chain() == chain {
                    kept
                } else {
                    900
                },
                "{network:?} after a replacement at {height}"
            );
        }
    }
}

#[test]
fn a_checkpoint_of_a_shared_client_judges_the_cut_of_every_route_on_its_chain() {
    use iroha_data_model::sccp::light_client::{SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1};

    let state = blank_state();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    let chain = SccpNetworkV1::TonTestnet;
    let cut = source(120);
    let mut retained = SccpLcCheckpointV1 {
        data: SccpLcCheckpointDataV1 {
            source_height: cut.source_height,
            block_hash: cut.block_hash,
            state_root: None,
            receipts_or_tx_root: [7; 32],
            source_time_ms: cut.source_time_ms,
        },
        recorded_at_taira_ms: 1,
        origin: SccpLcCheckpointOriginV1::Advance,
    };
    for same_block in [true, false] {
        if !same_block {
            retained.data.block_hash = [4; 32];
        }
        store::light_client_checkpoints::insert(&mut stx, (chain, cut.source_height), retained)
            .unwrap();
        let view = light_clients::WorldLightClientView(&*stx.world);
        for route in SCCP_ROUTE_NETWORKS_V1 {
            assert_eq!(
                checkpoint_agrees(&view, route, cut),
                same_block || route.source_chain() != chain,
                "{route:?}"
            );
        }
    }
}

#[test]
fn freeze_and_reinitialization_restart_grace_without_extending_the_source_cut() {
    use iroha_data_model::sccp::light_client::{SccpLcFreezeReasonV1, SccpLcParliamentFreezeV1};

    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    let key = (ETH, 1);
    store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
    let mut route = sample_route(ETH);
    route.revisions.get_mut(&1).unwrap().quarantine = Some(SccpQuarantineV1 {
        certificate_id: [1; 32],
        since_height: 1,
    });
    store::routes::insert(&mut stx, ETH, route).unwrap();
    open(&mut stx, ETH, 1, 1).unwrap();
    accept_proof(&mut stx, key, source(120)).unwrap();
    let (record, window) = pin_source(&mut stx);
    let conflict = SccpLcPointV1 {
        block_hash: [4; 32],
        ..window.source
    };
    let late = SccpLcPointV1 {
        source_time_ms: window.source.source_time_ms + 1,
        ..window.source
    };
    for invalid in [
        conflict,
        late,
        SccpLcPointV1 {
            source_height: 119,
            ..late
        },
    ] {
        assert!(accept_proof(&mut stx, key, invalid).is_err());
    }
    assert_eq!(risk::get(&*stx.world, key).proof_window, Some(window));
    let mut client = store::light_clients::get(&*stx.world, &ETH)
        .unwrap()
        .clone();
    client.frozen = Some(SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
        proposal_id: [5; 32],
    }));
    store::light_clients::insert(&mut stx, ETH, client.clone()).unwrap();
    let deadline = window.start_lc + window.window_ms;
    store::liability_clock::set(&mut stx, deadline);
    records::put(&mut stx, key, record).unwrap();
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    assert!(!is_reconciled(&*stx.world, ETH, 1));
    assert_eq!(
        risk::get(&*stx.world, key).proof_window.unwrap().start_lc,
        deadline
    );
    client.frozen = None;
    for invalid in [
        conflict,
        SccpLcPointV1 {
            source_height: 121,
            source_time_ms: window.source.source_time_ms - 1,
            ..window.source
        },
    ] {
        client.head.latest_finalized = invalid;
        store::light_clients::insert(&mut stx, ETH, client.clone()).unwrap();
        assert!(accept_proof(&mut stx, key, window.source).is_err());
        records::put(&mut stx, key, record).unwrap();
        assert!(end_one(&mut stx, ETH, 1).unwrap());
        assert!(!is_reconciled(&*stx.world, ETH, 1));
        assert_eq!(
            risk::get(&*stx.world, key).proof_window.unwrap().source,
            window.source
        );
    }
    client.head.latest_finalized = window.source;
    client.head.latest_finalized.source_height += 1;
    store::light_clients::insert(&mut stx, ETH, client.clone()).unwrap();
    // The client that pinned the cut has moved to 121 and retains another block 120. It
    // cannot overrule its own cut, even for a proof from 119.
    use iroha_data_model::sccp::light_client::{
        SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcCheckpointV1,
    };
    let checkpoint = |point: SccpLcPointV1| SccpLcCheckpointV1 {
        data: SccpLcCheckpointDataV1 {
            source_height: point.source_height,
            block_hash: point.block_hash,
            state_root: None,
            receipts_or_tx_root: [7; 32],
            source_time_ms: point.source_time_ms,
        },
        recorded_at_taira_ms: deadline,
        origin: SccpLcCheckpointOriginV1::Advance,
    };
    let cut_key = (ETH, window.source.source_height);
    for invalid in [conflict, late] {
        store::light_client_checkpoints::insert(&mut stx, cut_key, checkpoint(invalid)).unwrap();
        assert!(accept_proof(&mut stx, key, source(119)).is_err());
        records::put(&mut stx, key, record).unwrap();
        assert!(end_one(&mut stx, ETH, 1).unwrap());
        let stalled = risk::get(&*stx.world, key).proof_window.unwrap();
        assert_eq!(stalled.source, window.source);
        assert_eq!(stalled.light_client_revision, window.light_client_revision);
        assert!(!is_reconciled(&*stx.world, ETH, 1));
    }
    store::set_governance_revision(&mut stx, SccpGovernanceSubjectV1::LightClient(ETH), 2);
    // A replacement that contradicts the cut could never prove an event under it. Its own head
    // becomes the cut, whichever way it disagrees, and the whole grace starts again.
    let advanced = client.head.latest_finalized;
    let behind = SccpLcPointV1 {
        source_height: 119,
        block_hash: [6; 32],
        ..window.source
    };
    for (head, retained) in [
        (advanced, Some(conflict)),
        (advanced, Some(late)),
        (conflict, None),
        (
            SccpLcPointV1 {
                source_time_ms: late.source_time_ms,
                ..behind
            },
            None,
        ),
    ] {
        let before = risk::get(&*stx.world, key);
        let mut trial = before;
        // The replacement's initialization forgets heights above its own head.
        trial.latest_verified_height = trial.latest_verified_height.min(head.source_height);
        risk::put(&mut stx, key, trial).unwrap();
        let mut replacement = client.clone();
        replacement.head.latest_finalized = head;
        store::light_clients::insert(&mut stx, ETH, replacement).unwrap();
        match retained {
            Some(point) => {
                store::light_client_checkpoints::insert(&mut stx, cut_key, checkpoint(point))
                    .unwrap();
            }
            None => {
                store::light_client_checkpoints::remove(&mut stx, cut_key);
            }
        }
        records::put(&mut stx, key, record).unwrap();
        assert!(end_one(&mut stx, ETH, 1).unwrap());
        let moved = risk::get(&*stx.world, key).proof_window.unwrap();
        assert_eq!(
            moved,
            SccpProofWindowV1 {
                source: head,
                light_client_revision: 2,
                start_lc: deadline,
                ..window
            },
            "a contradicting replacement supplies the cut"
        );
        assert!(!is_reconciled(&*stx.world, ETH, 1));
        accept_proof(&mut stx, key, head).expect("the replacement's own cut");
        risk::put(&mut stx, key, before).unwrap();
    }
    // A replacement that is only behind agrees with the cut, and has to catch up with it.
    let mut replacement = client.clone();
    replacement.head.latest_finalized = SccpLcPointV1 {
        source_time_ms: window.source.source_time_ms - 1,
        ..behind
    };
    store::light_clients::insert(&mut stx, ETH, replacement).unwrap();
    records::put(&mut stx, key, record).unwrap();
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    let waiting = risk::get(&*stx.world, key).proof_window.unwrap();
    assert_eq!(waiting.source, window.source);
    assert_eq!(waiting.light_client_revision, window.light_client_revision);
    store::light_clients::insert(&mut stx, ETH, client).unwrap();
    store::light_client_checkpoints::insert(&mut stx, cut_key, checkpoint(window.source)).unwrap();
    let resumed = deadline + window.window_ms;
    store::liability_clock::set(&mut stx, resumed);
    records::put(&mut stx, key, record).unwrap();
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    let resumed_window = risk::get(&*stx.world, key).proof_window.unwrap();
    assert_eq!(resumed_window.source, window.source);
    assert_eq!(resumed_window.light_client_revision, 2);
    assert_eq!(resumed_window.start_lc, resumed);
    assert!(accept_proof(&mut stx, key, source(121)).is_err());
    assert!(accept_proof(&mut stx, key, conflict).is_err());
    accept_proof(&mut stx, key, window.source).expect("exact cut survives replacement");
    accept_proof(&mut stx, key, source(119)).expect("still open at prior heights");
    store::liability_clock::set(&mut stx, resumed + window.window_ms);
    records::put(&mut stx, key, record).unwrap();
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    assert!(is_reconciled(&*stx.world, ETH, 1));
}

#[test]
fn window_opens_once_and_close_reserves_refunds_without_scanning_claims() {
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
    let mut route = sample_route(ETH);
    let revision = route.revisions.get_mut(&1).unwrap();
    revision.activation = SccpRouteActivationV1::InboundOnly;
    revision.liability = 100;
    store::routes::insert(&mut stx, ETH, route.clone()).unwrap();
    assert!(open(&mut stx, ETH, 1, 1).is_err());
    route.revisions.get_mut(&1).unwrap().quarantine = Some(SccpQuarantineV1 {
        certificate_id: [1; 32],
        since_height: 1,
    });
    store::routes::insert(&mut stx, ETH, route).unwrap();
    assert!(open(&mut stx, ETH, 1, 0).is_err());
    assert!(open(&mut stx, ETH, 1, u64::MAX).is_err());
    open(&mut stx, ETH, 1, 1).unwrap();
    assert!(open(&mut stx, ETH, 1, 1).is_err());
    assert!(!end_one(&mut stx, ETH, 1).unwrap());
    records::add_pending_refund(&mut stx, (ETH, 1), 20).unwrap();
    let now = stx.block_unix_timestamp_ms();
    // Test DATA moves the enacting time into the past; the production close path itself runs.
    let mut record = *records::get(&*stx.world, &(ETH, 1)).unwrap();
    record.opened_at_ms = now - 1;
    record.closes_at_ms = now;
    record.forged_supply = 20;
    records::put(&mut stx, (ETH, 1), record).unwrap();
    // A missing light client only reschedules the due item.
    assert!(end_one(&mut stx, ETH, 1).unwrap());
    assert!(records::earliest_due(&*stx.world, now).is_none());
    assert!(!is_reconciled(&*stx.world, ETH, 1));
    assert!(!end_one(&mut stx, ETH, 1).unwrap());
    adjust_face(&mut stx, (ETH, 1), 100, true).unwrap();
    close_with_source(&mut stx);
    assert!(!end_one(&mut stx, ETH, 1).unwrap());
    let closed = records::get(&*stx.world, &(ETH, 1)).unwrap();
    assert_eq!(
        closed.rho,
        Some(SccpReconciliationRatioV1 {
            backing: 80,
            denominator: 100
        })
    );
    assert!(is_reconciled(&*stx.world, ETH, 1));
    assert_eq!(records::earliest_due(&*stx.world, u64::MAX), None);
    assert_eq!(
        claim_payout(&*stx.world, ETH, 1, 100, 100).unwrap(),
        Some(80)
    );
    assert!(open(&mut stx, ETH, 1, 10).is_err());
}

#[test]
fn forged_mint_actual_bsc_receipt_proof_counts_once_and_checks_payload_and_window() {
    use crate::smartcontracts::isi::sccp::test_support::authority;
    use iroha_data_model::{
        block::BlockHeader,
        sccp::{
            governance::SccpInitializeLightClientActionV1,
            light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
            outbound::{SccpOutboundMessageRecordV1, SccpOutboundStatusV1},
            reconciliation::{SccpForgedMintPayloadV1, SccpForgedMintProofV1},
        },
    };
    use iroha_sccp::{
        ethereum_source::EthereumLogV1,
        light_client::{
            bsc::{BscProofAnchorV1, BscSourceProofV1},
            ethereum::{EthereumEventSelectorV1, EthereumLogRefV1},
            proof::SccpSourceProofV1,
        },
        test_support::{
            bsc::SyntheticParliaChainV1,
            ethereum::{receipt_root_and_proof, successful_receipt},
        },
        v1::{evm_abi::FinalizedLogV1, payload::SccpTransferPayloadV1},
    };
    let network = SccpNetworkV1::BscMainnet;
    let now = SyntheticParliaChainV1::time_ms(5_400) + 2_000;
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(2).unwrap(),
        None,
        None,
        now,
        0,
    ));
    let mut stx = block.transaction();
    store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
    let payload = SccpTransferPayloadV1::outbound(
        network,
        7,
        1,
        now + 86_400_000,
        100,
        vec![1, 2, 3],
        vec![0x42; 20],
    )
    .unwrap();
    let message_id = payload.message_id(stx.network_id().as_bytes()).unwrap();
    let bytes = payload.encode().unwrap();
    let finalized = FinalizedLogV1 {
        message_id,
        nonce: 7,
        recipient: [0x42; 20],
        token_amount: 100,
    };
    let (topics, data) = finalized.encode();
    let (root, receipt_proof) = receipt_root_and_proof(
        &[successful_receipt(vec![EthereumLogV1 {
            address: [0x33; 20],
            topics,
            data,
        }])],
        0,
    );
    let chain = SyntheticParliaChainV1::new([37; 32], 21, 16).with_receipts_root(5_390, root);
    light_clients::initialize(
        &mut stx,
        &SccpInitializeLightClientActionV1 {
            network,
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            bootstrap: chain.bootstrap(5),
        },
        [0x44; 32],
    )
    .unwrap();
    let mut route = sample_route(network);
    route.revisions.get_mut(&1).unwrap().quarantine = Some(SccpQuarantineV1 {
        certificate_id: [1; 32],
        since_height: 1,
    });
    store::routes::insert(&mut stx, network, route).unwrap();
    open(&mut stx, network, 1, 10_000).unwrap();
    let step = chain.step(5_390, 5_400, 5_000, None);
    let proof = SccpSourceProofV1::Bsc(BscSourceProofV1 {
        anchor: BscProofAnchorV1::Finality(step.finality),
        headers: step.headers,
        transaction_index: 0,
        receipt_proof,
        event: EthereumEventSelectorV1::Finalized(EthereumLogRefV1 { log_index: 0 }),
    })
    .to_bytes()
    .unwrap();
    let instruction = ProveSccpForgedMintV1 {
        network,
        revision: 1,
        proof: SccpForgedMintProofV1 {
            source: proof,
            payload: SccpForgedMintPayloadV1::new(bytes.clone()).unwrap(),
        },
    };
    stx.apply();
    // Each submitted proof owns its original per-transaction verification allowance.
    // A payload mismatch also rolls back any checkpoints the authentic proof revealed.
    let mut stx = block.transaction();
    let mut changed_payload = payload.clone();
    changed_payload.amount = 101;
    let mut invalid = instruction.clone();
    invalid.proof.payload =
        SccpForgedMintPayloadV1::new(changed_payload.encode().unwrap()).unwrap();
    assert!(execute_prove(&(invalid), &authority(1), &mut stx).is_err());
    assert_eq!(
        records::get(&*stx.world, &(network, 1))
            .unwrap()
            .forged_supply,
        0
    );
    drop(stx);
    let mut stx = block.transaction();
    let mut accounting = *records::get(&*stx.world, &(network, 1)).unwrap();
    accounting.forged_supply = u128::MAX - 99;
    records::put(&mut stx, (network, 1), accounting).unwrap();
    assert!(execute_prove(&(instruction.clone()), &authority(1), &mut stx).is_err());
    accounting.forged_supply = 0;
    records::put(&mut stx, (network, 1), accounting).unwrap();
    // The source event is real, but an id already recorded for this revision is not forgery.
    store::outbound_messages::insert(
        &mut stx,
        message_id,
        SccpOutboundMessageRecordV1 {
            network,
            revision: 1,
            nonce: 7,
            height: 1,
            commitment_index: 0,
            deadline_ms: payload.deadline_ms,
            sender: authority(1),
            amount: 100,
            payload: bytes,
            leaf: [0; 32],
            status: SccpOutboundStatusV1::Recorded,
        },
    )
    .unwrap();
    assert!(execute_prove(&(instruction.clone()), &authority(1), &mut stx).is_err());
    store::outbound_messages::remove(&mut stx, message_id);
    execute_prove(&(instruction.clone()), &authority(1), &mut stx)
        .expect("actual finalized receipt is priced once");
    assert_eq!(
        records::get(&*stx.world, &(network, 1))
            .unwrap()
            .forged_supply,
        100
    );
    assert!(records::proven(&*stx.world, (network, 1), &message_id));
    assert_eq!(
        risk::get(&*stx.world, (network, 1)).latest_verified_height,
        5_390
    );
    assert!(execute_prove(&(instruction.clone()), &authority(1), &mut stx).is_err());
    let mut accounting = *records::get(&*stx.world, &(network, 1)).unwrap();
    accounting.opened_at_ms = now - 1;
    accounting.closes_at_ms = now;
    accounting.rho = Some(SccpReconciliationRatioV1 {
        backing: 0,
        denominator: 1,
    });
    records::put(&mut stx, (network, 1), accounting).unwrap();
    assert!(
        execute_prove(&(instruction), &authority(1), &mut stx)
            .unwrap_err()
            .to_string()
            .contains("closed")
    );
    assert_eq!(
        records::get(&*stx.world, &(network, 1))
            .unwrap()
            .forged_supply,
        100
    );
}
