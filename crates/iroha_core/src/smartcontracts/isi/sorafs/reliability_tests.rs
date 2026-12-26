// Regression tests for the governed SoraFS reliability successor.
use crate::smartcontracts::isi::sorafs_provider_admission::test_fixture::{
    enact_for_test, key, raw, revocation_of, seed_admission_for_test,
};
use iroha_data_model::sorafs::provider_admission::{
    ProviderAdmissionCouncilPolicyV1, governance::ProviderAdmissionGovernanceActionV1,
};

fn reliability_state() -> State {
    with_reliability(make_state())
}

fn with_reliability(state: State) -> State {
    crate::runtime::activate_additions_for_testing(
        &state.world,
        crate::runtime::catalog::additions::SORAFS_RELIABILITY.module,
    )
    .expect("activate governed SoraFS reliability bundle");
    state
}

#[test]
fn sorafs_reliability_indexes_only_independent_full_term_replicas_and_preserves_evidence() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let register = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        alias: None,
        successor_of: None,
    };
    let seed = |tx: &mut StateTransaction<'_, '_>, owner: &AccountId, count, horizon| {
        seed_eligible_auto_replication_providers_for_test(
            tx,
            owner,
            count,
            StorageClass::Hot,
            &default_chunker(),
            (5, horizon),
            1,
        )
        .unwrap()
    };
    let shared = seed(&mut tx, &alice(), 3, 100_000);
    let short = seed(&mut tx, &bob(), 1, 86_400)[0];
    let third = AccountId::new(checked_ed25519_keypair().public_key().clone());
    let fourth = AccountId::new(checked_ed25519_keypair().public_key().clone());
    let third_id = seed(&mut tx, &third, 1, 100_000)[0];
    let balance = pin_fee_balance(&tx, &alice());
    register
        .clone()
        .execute(&alice(), &mut tx)
        .expect_err("only two independent owners cover full retention");
    assert_eq!(pin_fee_balance(&tx, &alice()), balance);
    assert!(reliability::rebuild(tx.world()).unwrap().is_empty());
    let fourth_id = seed(&mut tx, &fourth, 1, 100_000)[0];
    register.execute(&alice(), &mut tx).unwrap();
    let digest = default_digest();
    let id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let mut order = tx.world.replication_orders.get(&id).unwrap().clone();
    let payload = validate_stored_replication_order(&order, "test").unwrap();
    let selected: Vec<_> = payload
        .assignments
        .iter()
        .map(|a| ProviderId::new(a.provider_id))
        .collect();
    assert!(selected.contains(&third_id) && selected.contains(&fourth_id));
    assert!(!selected.contains(&short));
    let original = *shared.iter().find(|p| selected.contains(p)).unwrap();
    let spare = *shared.iter().find(|p| !selected.contains(p)).unwrap();
    assert_eq!(
        reliability::pending_orders(tx.world(), &digest).unwrap(),
        vec![id]
    );
    reliability::validate_index(tx.world()).unwrap();
    let declaration = tx
        .world
        .capacity_declarations
        .get(&original)
        .unwrap()
        .clone();
    let mut changed = validate_stored_capacity_declaration(&declaration, "original").unwrap();
    reliability::validate_renewal(tx.world(), &declaration, &changed).unwrap();
    changed.stake.pool_id[0] ^= 1;
    reliability::validate_renewal(tx.world(), &declaration, &changed)
        .expect_err("cannot rotate a stake pool while assigned");
    let authority = tx
        .world
        .provider_ingest_completion_authorities
        .get(&third_id)
        .unwrap()
        .clone();
    order
        .provider_completions
        .push(ReplicationOrderCompletionRecord {
            provider_id: third_id,
            completed_by: third,
            completion_epoch: 5,
            assignment_revision: 1,
            completion_authority: authority,
            finalized_anchor: ProviderIngestFinalizedAnchorV1 {
                height: 1,
                block_hash: [1; 32],
            },
        });
    tx.world.replication_orders.insert(id, order.clone());
    let mut conflicting = order.clone();
    let mut duplicate = order.provider_completions[0].clone();
    duplicate.provider_id = original;
    conflicting.provider_completions.push(duplicate);
    let pin = tx.world.pin_manifests.get(&digest).unwrap();
    reliability::validate_completion(tx.world(), pin, &conflicting, &payload)
        .expect_err("a rotated signer cannot acknowledge two replicas");
    tx.world
        .provider_ingest_completion_authorities
        .remove(third_id);
    let revision = |remove: ProviderId, add: ProviderId| {
        let mut assignments = payload.assignments.clone();
        assignments
            .iter_mut()
            .find(|a| a.provider_id == *remove.as_bytes())
            .unwrap()
            .provider_id = *add.as_bytes();
        assignments.sort_by_key(|a| a.provider_id);
        ReviseReplicationOrderAssignments {
            order_id: id,
            expected_assignment_revision: 1,
            next_assignment_revision: 2,
            assignments,
        }
    };
    revision(third_id, spare)
        .execute(&alice(), &mut tx)
        .expect_err("cannot remove a completed slot");
    revision(original, short)
        .execute(&alice(), &mut tx)
        .expect_err("insufficient term");
    readmit(&mut tx, spare, 1..5);
    let expired = revision(original, spare)
        .execute(&alice(), &mut tx)
        .expect_err("the spare's admission has expired");
    assert!(smart_contract_error_message(&expired).contains("no current native admission"));
    readmit(&mut tx, spare, 1..100);
    revision(original, spare)
        .execute(&alice(), &mut tx)
        .unwrap();
    revision(original, spare)
        .execute(&alice(), &mut tx)
        .expect_err("stale CAS");
    let mut repeated = revision(original, spare);
    repeated.assignments = payload.assignments.clone();
    repeated.expected_assignment_revision = 2;
    repeated.next_assignment_revision = 3;
    repeated
        .execute(&alice(), &mut tx)
        .expect_err("second revision in the same block");
    let revised = tx.world.replication_orders.get(&id).unwrap();
    assert_eq!(revised.assignment_revision, 2);
    reliability::validate_renewal(tx.world(), &declaration, &changed)
        .expect("the replaced provider no longer has an assignment");
    assert_eq!(revised.provider_completions, order.provider_completions);
    let profile = default_chunker().to_handle();
    assert_eq!(
        reliability::reserved(tx.world(), original, &profile).unwrap(),
        0
    );
    assert_eq!(
        reliability::reserved(tx.world(), spare, &profile).unwrap(),
        BYTES_PER_GIB
    );
    reliability::validate_index(tx.world()).unwrap();
    RetirePinManifest {
        digest,
        reason: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    assert!(
        reliability::pending_orders(tx.world(), &digest)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reliability::reserved(tx.world(), spare, &profile).unwrap(),
        0
    );
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_shares_capacity_in_bytes_and_rejects_corrupt_index() {
    assert!(reliability::fits(BYTES_PER_GIB - 1, 1, 1));
    let policy = default_policy();
    let baseline = make_state();
    let selected = reliability_state();
    let quote =
        |state: &State| quote_public_pin_fee(&state.world.view(), &policy, 1024, 5).unwrap();
    assert!(quote(&selected) < quote(&baseline));
    assert!(!reliability::fits(BYTES_PER_GIB, 1, 1));
    assert!(!reliability::fits(u64::MAX, u64::MAX, 1));
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction();
    let key: StatePath = "sorafs_pin_accounting_v1/replication/extra"
        .parse()
        .unwrap();
    assert!(
        reliability::prepare_activation(tx.world())
            .unwrap()
            .is_empty()
    );
    tx.world.smart_contract_state.insert(key, Vec::new());
    assert!(reliability::prepare_activation(tx.world()).is_err());
    assert!(reliability::validate_index(tx.world()).is_err());
}

#[test]
fn sorafs_reliability_only_independent_meters_can_charge_and_idle_capacity_is_no_strike() {
    let mut state = reliability_state();
    seed_sorafs_permissions(&mut state, &bob());
    state.gov.sorafs_telemetry.submitters.push(bob());
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (provider, declaration) = sample_capacity_record();
    let declared = declaration.committed_capacity_gib;
    register_governed_capacity_declaration(&mut tx, &alice(), declaration).unwrap();
    let record = CapacityTelemetryRecord::new(
        provider, 0, 1, declared, declared, 0, 0, 0, 10_000, 10_000, 0, 0, 0, 0, 0,
    )
    .with_nonce(1);
    let report = RecordCapacityTelemetry { record };
    report
        .clone()
        .execute(&alice(), &mut tx)
        .expect_err("meter cannot be the owner");
    report
        .clone()
        .execute(&bob(), &mut tx)
        .expect("authorized independent meter");
    report
        .execute(&bob(), &mut tx)
        .expect_err("nonces cannot be replayed");
    assert_eq!(
        tx.world
            .provider_credit_ledger
            .get(&provider)
            .unwrap()
            .under_delivery_strikes,
        0
    );
}

fn seed_completed_recovery_placement(
    tx: &mut StateTransaction<'_, '_>,
) -> (Vec<ProviderId>, PinManifestRecord, ReplicationOrderRecord) {
    let mut providers = Vec::new();
    for owner in [
        alice(),
        bob(),
        AccountId::new(checked_ed25519_keypair().public_key().clone()),
    ] {
        providers.extend(
            seed_eligible_auto_replication_providers_for_test(
                tx,
                &owner,
                1,
                StorageClass::Hot,
                &default_chunker(),
                (5, 100_000),
                1,
            )
            .unwrap(),
        );
    }
    RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), tx)
    .unwrap();
    let digest = default_digest();
    let pin = tx.world.pin_manifests.get(&digest).unwrap().clone();
    let id = derive_sorafs_auto_replication_order_id_v1(&digest);
    let pending = tx.world.replication_orders.get(&id).unwrap().clone();
    let completed = seed_order_completion(tx, &pin, &pending, &providers, 5);
    (providers, pin, completed)
}

fn seed_order_completion(
    tx: &mut StateTransaction<'_, '_>,
    pin: &PinManifestRecord,
    pending: &ReplicationOrderRecord,
    providers: &[ProviderId],
    epoch: u64,
) -> ReplicationOrderRecord {
    let mut completed = pending.clone();
    for provider in providers {
        let authority = tx
            .world
            .provider_ingest_completion_authorities
            .get(provider)
            .unwrap()
            .clone();
        completed
            .provider_completions
            .push(ReplicationOrderCompletionRecord {
                provider_id: *provider,
                completed_by: authority.completion_signer.clone(),
                completion_epoch: epoch,
                assignment_revision: 1,
                completion_authority: authority,
                finalized_anchor: ProviderIngestFinalizedAnchorV1 {
                    height: 1,
                    block_hash: [1; 32],
                },
            });
    }
    completed.status = ReplicationOrderStatus::Completed(epoch);
    reliability::update(tx.world(), pin, Some(pending), Some(&completed))
        .unwrap()
        .apply(tx);
    tx.world
        .replication_orders
        .insert(completed.order_id, completed.clone());
    completed
}

fn seed_recovery_spares(tx: &mut StateTransaction<'_, '_>, count: usize) -> Vec<ProviderId> {
    (0..count)
        .map(|_| {
            seed_eligible_auto_replication_providers_for_test(
                tx,
                &AccountId::new(checked_ed25519_keypair().public_key().clone()),
                1,
                StorageClass::Hot,
                &default_chunker(),
                (5, 100_000),
                1,
            )
            .unwrap()[0]
        })
        .collect()
}

fn planned_spare(issue: &IssueReplicationOrder) -> ProviderId {
    let payload = decode_canonical_with_limits::<ReplicationOrderV1>(
        &issue.order_payload,
        REPLICATION_ORDER_DECODE_LIMITS,
    )
    .unwrap();
    ProviderId::new(payload.assignments[0].provider_id)
}

fn seed_escalated_recovery_ticket(
    tx: &mut StateTransaction<'_, '_>,
    ticket: &str,
    source: [u8; 32],
    provider: ProviderId,
) {
    let epoch = repair_block_time_ms(tx).unwrap() / 1_000;
    seed_escalation_with_report_time(tx, ticket, source, provider, epoch);
}

fn seed_escalation_with_report_time(
    tx: &mut StateTransaction<'_, '_>,
    ticket: &str,
    source: [u8; 32],
    provider: ProviderId,
    reported_at: u64,
) {
    grant_repair_worker_permission(tx, &alice(), provider);
    let report = repair_report(
        ticket,
        provider,
        *default_digest().as_bytes(),
        &alice(),
        reported_at,
    );
    SubmitSorafsRepairTask::new(source, to_bytes(&report).unwrap())
        .execute(&alice(), tx)
        .unwrap();
    ApplySorafsRepairTaskAction::new(
        ticket.into(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim-recovery".into(),
        }),
    )
    .execute(&alice(), tx)
    .unwrap();
    let proposal = RepairSlashProposalV1 {
        version: REPAIR_SLASH_PROPOSAL_VERSION_V1,
        ticket_id: report.ticket_id,
        provider_id: *provider.as_bytes(),
        manifest_digest: report.evidence.manifest_digest,
        auditor_account: report.auditor_account,
        proposed_penalty: "0.000001".parse().unwrap(),
        submitted_at_unix: repair_block_time_ms(tx).unwrap() / 1_000,
        rationale: "repair SLA failed".into(),
        approval: None,
    };
    ApplySorafsRepairTaskAction::new(
        ticket.into(),
        2,
        SorafsRepairTaskActionV1::Escalate(SorafsRepairEscalateV1 {
            lease_generation: 1,
            slash_proposal_payload: to_bytes(&proposal).unwrap(),
            idempotency_key: "escalate-recovery".into(),
        }),
    )
    .execute(&alice(), tx)
    .unwrap();
}

#[test]
fn sorafs_reliability_plans_an_escalation_only_with_live_authority_and_survivors() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, original) = seed_completed_recovery_placement(&mut tx);
    let ticket = "REP-ESCALATED-1";
    seed_escalated_recovery_ticket(&mut tx, ticket, [0xA4; 32], providers[0]);
    let seed = |tx: &mut StateTransaction<'_, '_>, owner: &AccountId, count| {
        seed_eligible_auto_replication_providers_for_test(
            tx,
            owner,
            count,
            StorageClass::Hot,
            &default_chunker(),
            (5, 100_000),
            1,
        )
        .unwrap()
    };
    seed(&mut tx, &alice(), 2);
    plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
        .expect_err("another provider of the same owner is not an independent spare");
    let spare = seed(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        1,
    )[0];
    let removed = tx
        .world
        .provider_ingest_completion_authorities
        .get(&spare)
        .unwrap()
        .clone();
    tx.world
        .provider_ingest_completion_authorities
        .remove(spare);
    assert!(plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).is_err());
    tx.world
        .provider_ingest_completion_authorities
        .insert(spare, removed);
    assert!(plan_replication_recovery(tx.world(), &bob(), ticket, 5_000).is_err());
    assert!(plan_replication_recovery(tx.world(), &alice(), ticket, 4_999).is_err());
    let expiry = pin.policy.retention_epoch;
    assert!(plan_replication_recovery(tx.world(), &alice(), ticket, (expiry - 1) * 1_000).is_err());
    let late =
        plan_replication_recovery(tx.world(), &alice(), ticket, (expiry - 8) * 1_000).unwrap();
    assert_eq!(late.deadline_epoch, expiry - 1);
    let payload = decode_canonical_with_limits::<ReplicationOrderV1>(
        &late.order_payload,
        REPLICATION_ORDER_DECODE_LIMITS,
    )
    .unwrap();
    assert_eq!(payload.sla.ingest_deadline_secs, 7);
    assert_eq!(payload.assignments[0].provider_id, *spare.as_bytes());
    for source in &providers[1..] {
        tx.world
            .provider_ingest_completion_authorities
            .remove(*source);
    }
    let err = plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap_err();
    assert!(smart_contract_error_message(&err).contains("no eligible completed recovery source"));
    let survivor = original.provider_completion(providers[1]).unwrap();
    tx.world
        .provider_ingest_completion_authorities
        .insert(providers[1], survivor.completion_authority.clone());
    seed(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        1,
    );
    let planned = plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap();
    assert_eq!(
        planned,
        plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap()
    );
    planned.execute(&alice(), &mut tx).unwrap();
    let duplicate = "REP-ESCALATED-2";
    seed_escalated_recovery_ticket(&mut tx, duplicate, [0xA5; 32], providers[0]);
    let err = plan_replication_recovery(tx.world(), &alice(), duplicate, 5_000).unwrap_err();
    assert!(smart_contract_error_message(&err).contains("already covers"));
    assert_eq!(
        tx.world.replication_orders.get(&original.order_id),
        Some(&original)
    );
}

#[test]
fn sorafs_reliability_automatic_recovery_binds_the_exact_loss_and_terminal_millisecond() {
    let mut state = reliability_state();
    let header = block_header();
    let hash = iroha_crypto::HashOf::new(&header);
    let mut block = state.block(header);
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, _) = seed_completed_recovery_placement(&mut tx);
    let spare = seed_eligible_auto_replication_providers_for_test(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        1,
        StorageClass::Hot,
        &default_chunker(),
        (5, 100_000),
        1,
    )
    .unwrap()[0];
    let ticket = "REP-AUTOMATIC";
    let digest = *pin.digest.as_bytes();
    let lost = *providers[0].as_bytes();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    state.push_block_hash_for_testing(hash);

    transact_repair(&mut state, 2, 6_000, |tx| {
        seed_escalated_recovery_ticket(tx, ticket, [0xA6; 32], providers[0]);
        seed_escalation_with_report_time(tx, "REP-STALE", [0xA8; 32], providers[0], 4);
        seed_escalation_with_report_time(tx, "REP-TIED", [0xA9; 32], providers[0], 5);
        Ok(())
    })
    .unwrap();
    transact_repair(&mut state, 3, 6_500, |tx| {
        // A later appeal advances updated_at, but cannot make an old failure
        // eligible under a newer operator authorization in the same second.
        SubmitSorafsRepairAppeal::new(
            ticket.into(),
            3,
            [0xA7; 32],
            "provider response".into(),
            "appeal-recovery".into(),
        )
        .execute(&alice(), tx)?;
        let plan = |issuer: &AccountId, name: &str, manifest, provider, start, now| {
            reliability::recovery::plan_for_authorized_loss(
                tx.world(),
                issuer,
                name,
                (manifest, provider),
                start,
                now,
                &mut |_| Ok(true),
            )
        };
        let manual = plan_replication_recovery(tx.world(), &alice(), ticket, 6_500)?;
        for start in [1, 5_999, 6_000] {
            assert_eq!(plan(&alice(), ticket, digest, lost, start, 6_500)?, manual);
        }
        for start in [0, 6_001, 6_500, 6_501] {
            assert!(plan(&alice(), ticket, digest, lost, start, 6_500).is_err());
        }
        for stale in ["REP-STALE", "REP-TIED"] {
            plan_replication_recovery(tx.world(), &alice(), stale, 6_500)?;
            let err = plan(&alice(), stale, digest, lost, 1, 6_500).unwrap_err();
            assert!(smart_contract_error_message(&err).contains("after the lost copy"));
        }
        assert!(plan(&alice(), ticket, digest, lost, 1, 6_499).is_err());
        assert!(plan(&bob(), ticket, digest, lost, 1, 6_500).is_err());
        assert!(plan(&alice(), "REP-OTHER", digest, lost, 1, 6_500).is_err());
        assert!(plan(&alice(), ticket, [0x97; 32], lost, 1, 6_500).is_err());
        assert!(plan(&alice(), ticket, digest, *providers[1].as_bytes(), 1, 6_500).is_err());
        assert!(tx.world.replication_orders.get(&manual.order_id).is_none());
        assert_eq!(
            reliability::reserved(tx.world(), spare, &pin.chunker.to_handle())?,
            0
        );
        let loss = reliability::recovery::loss_key(&pin.digest, lost);
        assert!(tx.world.smart_contract_state.get(&loss).is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn sorafs_reliability_automatic_recovery_selects_only_admitted_peers() {
    let mut state = reliability_state();
    let header = block_header();
    let hash = iroha_crypto::HashOf::new(&header);
    let mut block = state.block(header);
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, _) = seed_completed_recovery_placement(&mut tx);
    let spares = seed_eligible_auto_replication_providers_for_test(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        2,
        StorageClass::Hot,
        &default_chunker(),
        (5, 100_000),
        1,
    )
    .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    state.push_block_hash_for_testing(hash);

    transact_repair(&mut state, 2, 7_000, |tx| {
        let ticket = "REP-ADMISSIONS";
        seed_escalated_recovery_ticket(tx, ticket, [0xB1; 32], providers[0]);
        let plan =
            |admitted: &mut dyn FnMut(ProviderId) -> Result<bool, InstructionExecutionError>| {
                reliability::recovery::plan_for_authorized_loss(
                    tx.world(),
                    &alice(),
                    ticket,
                    (*pin.digest.as_bytes(), *providers[0].as_bytes()),
                    5_000,
                    7_000,
                    admitted,
                )
            };
        let manual = plan_replication_recovery(tx.world(), &alice(), ticket, 7_000)?;
        let first = planned_spare(&manual);
        let alternative = plan(&mut |id| Ok(id != first && id != providers[1]))?;
        assert!(spares.contains(&planned_spare(&alternative)));
        assert_ne!(first, planned_spare(&alternative));
        let no_source = plan(&mut |id| Ok(spares.contains(&id))).unwrap_err();
        assert!(
            smart_contract_error_message(&no_source)
                .contains("no eligible completed recovery source")
        );
        let no_spare = plan(&mut |id| Ok(providers.contains(&id))).unwrap_err();
        assert!(
            smart_contract_error_message(&no_spare)
                .contains("no eligible independent recovery spare")
        );
        let ambiguous = plan(&mut |id| {
            if id == first {
                Err(invalid_parameter("ambiguous admission"))
            } else {
                Ok(true)
            }
        })
        .unwrap_err();
        assert!(smart_contract_error_message(&ambiguous).contains("ambiguous admission"));
        assert!(tx.world.replication_orders.get(&manual.order_id).is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn sorafs_reliability_recovery_reads_current_native_admissions_on_one_certified_view() {
    use crate::{
        query::provider_admission::with_finalized_provider_admission_records,
        smartcontracts::isi::sorafs_provider_admission::test_fixture::{
            NOW, ProviderAdmissionTestFixtureV1 as Fixture, sign_envelope,
        },
    };

    let mut fixture = Fixture::new();
    fixture.envelope.retention_epoch = NOW + 2;
    sign_envelope(&mut fixture.envelope, &fixture.policy, &fixture.signer);
    fixture.admit();
    let peer = fixture.provider();
    let check = |fixture: &Fixture, at| {
        with_finalized_provider_admission_records(
            &fixture.state.view(),
            at,
            |ledger_ms, admitted| {
                assert!(ledger_ms >= (NOW + 1) * 1_000);
                assert!(admitted(ProviderId::new([0xFF; 32])).unwrap().is_none());
                admitted(peer).map(|record| record.is_some())
            },
        )
        .and_then(std::convert::identity)
    };
    assert!(check(&fixture, NOW + 1).unwrap());
    assert!(!check(&fixture, NOW + 2).unwrap());
    fixture.commit(|_| {}, true);
    assert!(!check(&fixture, NOW + 1).unwrap());

    let mut revoked = Fixture::new();
    revoked.admit();
    revoked.revoke();
    assert!(!check(&revoked, NOW + 2).unwrap());
    revoked.commit(|_| {}, false);
    assert!(check(&revoked, NOW + 3).is_err());
}

#[test]
fn sorafs_reliability_expired_recovery_never_restores_a_lost_source() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, original) = seed_completed_recovery_placement(&mut tx);
    let spare = seed_eligible_auto_replication_providers_for_test(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        1,
        StorageClass::Hot,
        &default_chunker(),
        (5, 100_000),
        1,
    )
    .unwrap()[0];
    seed_escalated_recovery_ticket(&mut tx, "REP-FIRST", [0xA1; 32], providers[0]);
    seed_escalated_recovery_ticket(&mut tx, "REP-RETRY", [0xA3; 32], providers[0]);
    let first = plan_replication_recovery(tx.world(), &alice(), "REP-FIRST", 5_000).unwrap();
    let id = first.order_id;
    let epoch = first.deadline_epoch + 1;
    first.execute(&alice(), &mut tx).unwrap();
    let loss = reliability::recovery::loss_key(&pin.digest, *providers[0].as_bytes());
    assert!(tx.world.smart_contract_state.get(&loss).is_some());
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(block_header_at_epoch(epoch));
    let mut tx = block.transaction();
    ExpireReplicationOrder::new(id, epoch)
        .execute(&alice(), &mut tx)
        .unwrap();
    assert!(
        reliability::recovery::live(tx.world(), &pin)
            .unwrap()
            .is_empty()
    );
    let expired = tx.world.replication_orders.get(&id).unwrap().clone();
    assert_eq!(
        routing_loss(tx.world(), &pin, &expired).unwrap(),
        *providers[0].as_bytes()
    );
    assert!(!lost_copy_is_covered(tx.world(), &pin, *providers[0].as_bytes()).unwrap());
    reliability::validate_index(tx.world()).unwrap();
    let marker = tx.world.smart_contract_state.remove(loss.clone()).unwrap();
    assert!(routing_loss(tx.world(), &pin, &expired).is_err());
    assert!(reliability::validate_index(tx.world()).is_err());
    tx.world.smart_contract_state.insert(loss, marker);
    // Attempts are strictly ordered, so none starts in the second one ended.
    let tied =
        plan_replication_recovery(tx.world(), &alice(), "REP-RETRY", epoch * 1_000).unwrap_err();
    assert!(smart_contract_error_message(&tied).contains("previous attempt ended"));
    // A finding from before the expiry cannot restart an automatic replacement.
    // An authorized operator may still act on it.
    let next = epoch + 1;
    plan_replication_recovery(tx.world(), &alice(), "REP-RETRY", next * 1_000).unwrap();
    let retry = reliability::recovery::plan_for_authorized_loss(
        tx.world(),
        &alice(),
        "REP-RETRY",
        (*pin.digest.as_bytes(), *providers[0].as_bytes()),
        5_000,
        next * 1_000,
        &mut |_| Ok(true),
    )
    .unwrap_err();
    assert!(smart_contract_error_message(&retry).contains("any earlier attempt ended"));

    // The first provider is still admitted, but its completed receipt predates
    // the loss. Revoking the last survivor must leave no usable source.
    seed_escalated_recovery_ticket(&mut tx, "REP-SECOND", [0xA2; 32], providers[1]);
    tx.world
        .provider_ingest_completion_authorities
        .remove(providers[2]);
    let err =
        plan_replication_recovery(tx.world(), &alice(), "REP-SECOND", epoch * 1_000).unwrap_err();
    assert!(smart_contract_error_message(&err).contains("no eligible completed recovery source"));
    let source = original.provider_completion(providers[2]).unwrap();
    tx.world
        .provider_ingest_completion_authorities
        .insert(providers[2], source.completion_authority.clone());
    let second =
        plan_replication_recovery(tx.world(), &alice(), "REP-SECOND", epoch * 1_000).unwrap();
    assert_eq!(
        reliability::recovery::plan_for_authorized_loss(
            tx.world(),
            &alice(),
            "REP-SECOND",
            (*pin.digest.as_bytes(), *providers[1].as_bytes()),
            5_000,
            epoch * 1_000,
            &mut |_| Ok(true),
        )
        .unwrap(),
        second
    );
    let next_id = second.order_id;
    second.execute(&alice(), &mut tx).unwrap();
    let active = tx.world.replication_orders.get(&next_id).unwrap();
    assert_eq!(
        reliability::recovery::source_candidates(tx.world(), &pin, active, spare, epoch).unwrap(),
        BTreeSet::from([*providers[2].as_bytes()])
    );
    reliability::validate_index(tx.world()).unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(block_header_at_epoch(pin.policy.retention_epoch));
    assert_eq!(
        expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
        1
    );
    let history = reliability::rebuild(&block.world).unwrap();
    let retired = block.world.pin_manifests.get(&pin.digest).unwrap();
    assert!(matches!(retired.status, PinStatus::Retired(_)));
    for (lost, order_id) in providers[..2].iter().zip([id, next_id]) {
        assert!(history.contains_key(&reliability::recovery::loss_key(
            &pin.digest,
            *lost.as_bytes()
        )));
        // Both the already expired order and the one closed by retirement
        // can be reconciled after a restart, only against the retired pin.
        let order = block.world.replication_orders.get(&order_id).unwrap();
        assert_eq!(
            routing_loss(&block.world, retired, order).unwrap(),
            *lost.as_bytes()
        );
        assert!(routing_loss(&block.world, &pin, order).is_err());
    }
    reliability::validate_index(&block.world).unwrap();
}

#[test]
fn sorafs_reliability_requires_failed_ticket_for_an_independent_supplemental_copy() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, completed) = seed_completed_recovery_placement(&mut tx);
    let digest = pin.digest;
    let id = completed.order_id;
    let spare = seed_eligible_auto_replication_providers_for_test(
        &mut tx,
        &AccountId::new(checked_ed25519_keypair().public_key().clone()),
        1,
        StorageClass::Hot,
        &default_chunker(),
        (5, 100_000),
        1,
    )
    .unwrap()[0];
    let ticket = "REP-LOST-1";
    let mut recovery = validate_stored_replication_order(&completed, "test").unwrap();
    recovery.target_replicas = 1;
    recovery.assignments.truncate(1);
    recovery.assignments[0].provider_id = *spare.as_bytes();
    recovery.order_id = ReplicationOrderV1::recovery_id(digest.as_bytes(), ticket);
    recovery.metadata = vec![CapacityMetadataEntry {
        key: "sorafs.repair_ticket".into(),
        value: ticket.into(),
    }];
    let request = IssueReplicationOrder {
        order_id: ReplicationOrderId::new(recovery.order_id),
        order_payload: norito::encode_canonical(&recovery).unwrap(),
        issued_epoch: 5,
        deadline_epoch: recovery.deadline_at,
        musubi_archive: None,
    };
    request
        .clone()
        .execute(&alice(), &mut tx)
        .expect_err("no repair ticket");
    assert!(
        reliability::recovery::plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
            .is_err()
    );
    grant_repair_worker_permission(&mut tx, &alice(), providers[0]);
    let report = repair_report(ticket, providers[0], *digest.as_bytes(), &alice(), 5);
    SubmitSorafsRepairTask::new([0xE3; 32], to_bytes(&report).unwrap())
        .execute(&alice(), &mut tx)
        .unwrap();
    request
        .clone()
        .execute(&alice(), &mut tx)
        .expect_err("ticket still open");
    assert!(
        reliability::recovery::plan_for_authorized_loss(
            tx.world(),
            &alice(),
            ticket,
            (*digest.as_bytes(), *providers[0].as_bytes()),
            5_000,
            5_000,
            &mut |_| Ok(true),
        )
        .is_err()
    );
    assert!(
        reliability::recovery::plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
            .is_err()
    );
    ApplySorafsRepairTaskAction::new(
        ticket.into(),
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MIN_LEASE_MS_V1,
            idempotency_key: "claim-spare".into(),
        }),
    )
    .execute(&alice(), &mut tx)
    .unwrap();
    ApplySorafsRepairTaskAction::new(
        ticket.into(),
        2,
        SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
            lease_generation: 1,
            failure_digest: [0xD7; 32],
            idempotency_key: "lost-copy".into(),
        }),
    )
    .execute(&alice(), &mut tx)
    .unwrap();
    let planned =
        reliability::recovery::plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
            .unwrap();
    assert_eq!(planned, request);
    // Same-second report and receipt have no provable ordering.
    let err = reliability::recovery::plan_for_authorized_loss(
        tx.world(),
        &alice(),
        ticket,
        (*digest.as_bytes(), *providers[0].as_bytes()),
        5_000,
        5_000,
        &mut |_| Ok(true),
    )
    .unwrap_err();
    assert!(smart_contract_error_message(&err).contains("after the lost copy"));
    for field in ["availability", "proof", "deadline", "window"] {
        let mut weaker = recovery.clone();
        match field {
            "availability" => weaker.sla.min_availability_percent_milli -= 1,
            "proof" => weaker.sla.min_por_success_percent_milli -= 1,
            "deadline" => weaker.sla.ingest_deadline_secs -= 1,
            "window" => {
                weaker.sla.ingest_deadline_secs += 1;
                weaker.deadline_at += 1;
            }
            _ => unreachable!(),
        }
        weaker
            .validate()
            .expect("valid standalone replication order");
        let mut modified = planned.clone();
        modified.deadline_epoch = weaker.deadline_at;
        modified.order_payload = norito::encode_canonical(&weaker).unwrap();
        let error = modified.execute(&alice(), &mut tx).unwrap_err();
        assert!(
            matches!(&error, InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains("original service levels")),
            "{field}: {error}"
        );
        assert!(tx.world.replication_orders.get(&planned.order_id).is_none());
    }
    assert_eq!(
        reliability::reserved(tx.world(), spare, &pin.chunker.to_handle()).unwrap(),
        0
    );
    planned.execute(&alice(), &mut tx).unwrap();
    assert!(
        reliability::recovery::plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
            .is_err()
    );
    request
        .execute(&alice(), &mut tx)
        .expect_err("ticket cannot authorize a second order");
    assert_eq!(tx.world.replication_orders.get(&id), Some(&completed));
    assert_eq!(
        reliability::reserved(tx.world(), spare, &default_chunker().to_handle()).unwrap(),
        BYTES_PER_GIB
    );
    assert_eq!(
        reliability::recovery::live(tx.world(), &pin).unwrap().len(),
        1
    );
    reliability::validate_index(tx.world()).unwrap();
    let recovery_id = ReplicationOrderId::new(recovery.order_id);
    let active = tx
        .world
        .replication_orders
        .get(&recovery_id)
        .unwrap()
        .clone();
    // Identical bytes are a legal ordinary manual order for a one-copy pin.
    // It releases only its pending and deadline markers, with no supplemental charge.
    let mut single = pin.clone();
    single.policy.min_replicas = 1;
    let ordinary = reliability::update(tx.world(), &single, Some(&active), None).unwrap();
    assert_eq!(ordinary.removals.len(), 2);
    assert!(ordinary.writes.is_empty());
    assert_eq!(
        reliability::routing_loss(tx.world(), &pin, &active).unwrap(),
        *providers[0].as_bytes()
    );
    let mut forged = active.clone();
    forged.assignment_revision += 1;
    assert!(reliability::routing_loss(tx.world(), &pin, &forged).is_err());
    assert!(reliability::routing_loss(tx.world(), &single, &active).is_err());
    let survivors = reliability::recovery::source_candidates(tx.world(), &pin, &active, spare, 5)
        .expect("pending supplemental order can pull from completed survivors");
    assert_eq!(
        survivors,
        BTreeSet::from([*providers[1].as_bytes(), *providers[2].as_bytes()])
    );
    assert!(
        reliability::recovery::source_candidates(tx.world(), &pin, &active, providers[0], 5)
            .is_err()
    );
    assert!(
        reliability::recovery::source_candidates(
            tx.world(),
            &pin,
            &active,
            spare,
            recovery.deadline_at + 1,
        )
        .is_err()
    );
    let current = tx
        .world
        .provider_ingest_completion_authorities
        .get(&spare)
        .unwrap()
        .clone();
    tx.world
        .provider_ingest_completion_authorities
        .remove(spare);
    assert!(reliability::recovery::source_candidates(tx.world(), &pin, &active, spare, 5).is_err());
    tx.world
        .provider_ingest_completion_authorities
        .insert(spare, current);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(block_header_at_epoch(pin.policy.retention_epoch));
    assert_eq!(
        expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
        1
    );
    assert!(matches!(
        block
            .world
            .replication_orders
            .get(&recovery_id)
            .unwrap()
            .status,
        ReplicationOrderStatus::Expired(_)
    ));
    assert_eq!(block.world.replication_orders.get(&id), Some(&completed));
    for provider in providers.into_iter().chain([spare]) {
        assert_eq!(
            reliability::reserved(&block.world, provider, &default_chunker().to_handle()).unwrap(),
            0
        );
    }
    reliability::validate_index(&block.world).unwrap();
    let mut tx = block.transaction();
    assert!(!pin_history::recycle(&mut tx, pin.policy.retention_epoch + 1).unwrap());
    assert!(tx.world.pin_manifests.get(&digest).is_some());
    assert!(reliability::recovery::source_candidates(tx.world(), &pin, &active, spare, 5).is_err());
}

#[test]
fn sorafs_reliability_replaces_a_lost_replacement_in_its_original_slot() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, _) = seed_completed_recovery_placement(&mut tx);
    let spares = seed_recovery_spares(&mut tx, 3);
    let lose = |tx: &mut StateTransaction<'_, '_>, ticket: &str, source, provider| {
        seed_escalated_recovery_ticket(tx, ticket, [source; 32], provider);
    };
    let covered = |world: &crate::state::WorldTransaction<'_, '_>, lost: ProviderId| {
        lost_copy_is_covered(world, &pin, *lost.as_bytes()).unwrap()
    };
    lose(&mut tx, "REP-A", 0xA1, providers[0]);
    assert!(!covered(tx.world(), providers[0]));
    let first = plan_replication_recovery(tx.world(), &alice(), "REP-A", 5_000).unwrap();
    let (first_id, b) = (first.order_id, planned_spare(&first));
    first.execute(&alice(), &mut tx).unwrap();
    // A spare that never acknowledged its copy has nothing to replace.
    lose(&mut tx, "REP-EARLY", 0xA2, b);
    let early = plan_replication_recovery(tx.world(), &alice(), "REP-EARLY", 5_000).unwrap_err();
    assert!(smart_contract_error_message(&early).contains("previously completed copy"));
    let pending = tx.world.replication_orders.get(&first_id).unwrap().clone();
    assert!(covered(tx.world(), providers[0]));
    let supplied = seed_order_completion(&mut tx, &pin, &pending, &[b], 5);
    assert!(covered(tx.world(), providers[0]));
    assert!(!covered(tx.world(), b) && !covered(tx.world(), providers[1]));
    reliability::validate_index(tx.world()).unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(block_header_at_epoch(6));
    let mut tx = block.transaction();
    lose(&mut tx, "REP-B", 0xA3, b);
    let second = reliability::recovery::plan_for_authorized_loss(
        tx.world(),
        &alice(),
        "REP-B",
        (*pin.digest.as_bytes(), *b.as_bytes()),
        6_000,
        6_000,
        &mut |_| Ok(true),
    )
    .unwrap();
    assert_eq!(
        second,
        plan_replication_recovery(tx.world(), &alice(), "REP-B", 6_000).unwrap()
    );
    let (second_id, c) = (second.order_id, planned_spare(&second));
    assert!(spares.contains(&c) && c != b);
    second.execute(&alice(), &mut tx).unwrap();
    let pending = tx.world.replication_orders.get(&second_id).unwrap().clone();
    // The lost replacement keeps its receipt and reservation like a lost original.
    let profile = pin.chunker.to_handle();
    for provider in [b, c] {
        assert_eq!(
            reliability::reserved(tx.world(), provider, &profile).unwrap(),
            BYTES_PER_GIB
        );
    }
    assert_eq!(tx.world.replication_orders.get(&first_id), Some(&supplied));
    let sources = |world: &crate::state::WorldTransaction<'_, '_>| {
        reliability::recovery::source_candidates(world, &pin, &pending, c, 6).unwrap()
    };
    let survivors = BTreeSet::from([*providers[1].as_bytes(), *providers[2].as_bytes()]);
    assert_eq!(sources(tx.world()), survivors);
    assert_eq!(
        routing_loss(tx.world(), &pin, &supplied).unwrap(),
        *providers[0].as_bytes()
    );
    assert_eq!(
        routing_loss(tx.world(), &pin, &pending).unwrap(),
        *b.as_bytes()
    );
    assert!(covered(tx.world(), providers[0]) && covered(tx.world(), b));
    // The chain covers one slot. Neither end admits a parallel replacement.
    for (ticket, source, provider) in [("REP-A2", 0xA4, providers[0]), ("REP-B2", 0xA5, b)] {
        lose(&mut tx, ticket, source, provider);
        let covered = plan_replication_recovery(tx.world(), &alice(), ticket, 6_000).unwrap_err();
        assert!(smart_contract_error_message(&covered).contains("already covers"));
    }
    // Another original slot recovers independently, without reusing a failed spare.
    lose(&mut tx, "REP-OTHER", 0xA6, providers[1]);
    let other = plan_replication_recovery(tx.world(), &alice(), "REP-OTHER", 6_000).unwrap();
    assert!(spares.contains(&planned_spare(&other)));
    assert!(![b, c].contains(&planned_spare(&other)));
    let completed = seed_order_completion(&mut tx, &pin, &pending, &[c], 6);
    reliability::validate_index(tx.world()).unwrap();
    // Restore derives the same markers from the retained orders alone.
    let marker = reliability::recovery::loss_key(&pin.digest, *b.as_bytes());
    let original_marker = tx
        .world
        .smart_contract_state
        .get(&reliability::recovery::loss_key(
            &pin.digest,
            *providers[0].as_bytes(),
        ))
        .unwrap()
        .clone();
    let stored = tx
        .world
        .smart_contract_state
        .insert(marker.clone(), original_marker)
        .unwrap();
    assert!(reliability::validate_index(tx.world()).is_err());
    tx.world.smart_contract_state.insert(marker, stored);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(block_header_at_epoch(pin.policy.retention_epoch));
    assert_eq!(
        expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
        1
    );
    let retired = block.world.pin_manifests.get(&pin.digest).unwrap();
    for (order, lost) in [(&supplied, providers[0]), (&completed, b)] {
        assert_eq!(
            routing_loss(&block.world, retired, order).unwrap(),
            *lost.as_bytes()
        );
    }
    for provider in providers.into_iter().chain(spares) {
        assert_eq!(
            reliability::reserved(&block.world, provider, &profile).unwrap(),
            0
        );
    }
    reliability::validate_index(&block.world).unwrap();
}

#[test]
fn sorafs_reliability_block_sweep_frees_an_overdue_replacement_for_a_fresh_retry() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, original) = seed_completed_recovery_placement(&mut tx);
    seed_recovery_spares(&mut tx, 2);
    let mut issued = Vec::new();
    for (ticket, source, provider) in [("REP-A", 0xA1, providers[0]), ("REP-B", 0xA2, providers[1])]
    {
        seed_escalated_recovery_ticket(&mut tx, ticket, [source; 32], provider);
        let issue = plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap();
        issued.push((issue.order_id, planned_spare(&issue)));
        issue.execute(&alice(), &mut tx).unwrap();
    }
    let deadline = tx
        .world
        .replication_orders
        .get(&issued[0].0)
        .unwrap()
        .deadline_epoch;
    let open = |world: &crate::state::WorldTransaction<'_, '_>| {
        issued
            .iter()
            .filter(|(id, _)| {
                world
                    .replication_orders
                    .get(id)
                    .unwrap()
                    .status
                    .is_pending()
            })
            .count()
    };
    // The deadline is inclusive. Afterwards a bounded sweep drains over several calls.
    assert!(!reliability::expire_overdue(&mut tx, deadline, 1).unwrap());
    assert_eq!(open(tx.world()), 2);
    for remaining in [1, 0] {
        assert!(reliability::expire_overdue(&mut tx, deadline + 1, 1).unwrap());
        assert_eq!(open(tx.world()), remaining);
        reliability::validate_index(tx.world()).unwrap();
    }
    assert!(!reliability::expire_overdue(&mut tx, deadline + 1, 1).unwrap());
    let profile = pin.chunker.to_handle();
    for (id, spare) in &issued {
        assert_eq!(
            tx.world.replication_orders.get(id).unwrap().status,
            ReplicationOrderStatus::Expired(deadline + 1)
        );
        assert_eq!(
            reliability::reserved(tx.world(), *spare, &profile).unwrap(),
            0
        );
    }
    assert_eq!(
        tx.world.replication_orders.get(&original.order_id),
        Some(&original)
    );
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    // A new report after the abandoned attempt restarts the automatic path.
    let now = deadline + 2;
    let mut block = state.block(block_header_at_epoch(now));
    let mut tx = block.transaction();
    seed_escalated_recovery_ticket(&mut tx, "REP-A2", [0xA3; 32], providers[0]);
    let retry = reliability::recovery::plan_for_authorized_loss(
        tx.world(),
        &alice(),
        "REP-A2",
        (*pin.digest.as_bytes(), *providers[0].as_bytes()),
        5_000,
        now * 1_000,
        &mut |_| Ok(true),
    )
    .unwrap();
    let id = retry.order_id;
    retry.execute(&alice(), &mut tx).unwrap();
    assert!(
        tx.world
            .replication_orders
            .get(&id)
            .unwrap()
            .status
            .is_pending()
    );
    assert_eq!(
        reliability::recovery::live(tx.world(), &pin).unwrap().len(),
        1
    );
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_block_start_closes_an_overdue_replacement_of_a_live_pin() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, original) = seed_completed_recovery_placement(&mut tx);
    seed_recovery_spares(&mut tx, 1);
    seed_escalated_recovery_ticket(&mut tx, "REP-A", [0xA1; 32], providers[0]);
    let issue = plan_replication_recovery(tx.world(), &alice(), "REP-A", 5_000).unwrap();
    let (id, spare) = (issue.order_id, planned_spare(&issue));
    issue.execute(&alice(), &mut tx).unwrap();
    let deadline = tx.world.replication_orders.get(&id).unwrap().deadline_epoch;
    // The pin outlives the order, so only the order sweep can close it here.
    assert!(deadline + 1 < pin.policy.retention_epoch);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let profile = pin.chunker.to_handle();
    for (now, status, bytes) in [
        (
            deadline,
            ReplicationOrderStatus::Pending,
            pin.content_length,
        ),
        (
            deadline + 1,
            ReplicationOrderStatus::Expired(deadline + 1),
            0,
        ),
    ] {
        let mut block = state.block(block_header_at_epoch(now));
        assert_eq!(
            expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
            0
        );
        let world = &block.world;
        assert_eq!(world.replication_orders.get(&id).unwrap().status, status);
        assert_eq!(
            reliability::reserved(world, spare, &profile).unwrap(),
            bytes
        );
        assert_eq!(world.pin_manifests.get(&pin.digest).unwrap(), &pin);
        assert_eq!(
            world.replication_orders.get(&original.order_id),
            Some(&original)
        );
        reliability::validate_index(world).unwrap();
    }
}

#[test]
fn sorafs_reliability_block_start_closes_a_limited_number_of_overdue_orders() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction();
    seed_recovery_spares(&mut tx, usize::from(default_policy().min_replicas));
    tx.apply();
    let count = RELIABILITY_EXPIRIES_PER_BLOCK + 1;
    let mut orders = Vec::new();
    // Each paid source has a bounded transcript. Build the full backlog
    // across independent sources, with every registration still executed.
    let seeds: Vec<_> = (1..=u8::try_from(count).unwrap()).collect();
    for group in seeds.chunks(8) {
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::prehashed([group[0]; Hash::LENGTH]));
        for &seed in group {
            let mut manifest = manifest_fixture(seed);
            manifest.content_length = 1;
            manifest.car_size = 4_096;
            RegisterPinManifest {
                manifest_payload: manifest.encode().unwrap(),
                alias: None,
                successor_of: None,
            }
            .execute(&alice(), &mut tx)
            .unwrap();
            let digest = ManifestDigest::from_manifest(&manifest).unwrap();
            orders.push(derive_sorafs_auto_replication_order_id_v1(&digest));
        }
        tx.apply();
    }
    let deadline = block
        .world
        .replication_orders
        .get(&orders[0])
        .unwrap()
        .deadline_epoch;
    block.commit_world_overlay_for_testing().unwrap();

    for (now, remaining) in [(deadline + 1, 1), (deadline + 2, 0)] {
        let mut block = state.block(block_header_at_epoch(now));
        assert_eq!(
            expire_pin_manifests_at_consensus_time(&mut block).unwrap(),
            0
        );
        let pending = orders
            .iter()
            .filter(|id| {
                let order = block.world.replication_orders.get(*id).unwrap();
                order.status.is_pending()
            })
            .count();
        assert_eq!(pending, remaining);
        reliability::validate_index(&block.world).unwrap();
        block.commit_world_overlay_for_testing().unwrap();
    }
}

#[test]
fn sorafs_reliability_bounds_the_pin_expiry_read_without_a_count_error() {
    let mut state = reliability_state();
    state.gov.sorafs_pin_policy.max_global_manifests = 1;
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (_, pin, _) = seed_completed_recovery_placement(&mut tx);
    let ends = pin.policy.retention_epoch;
    let first = (ends, pin.digest);
    let second = (ends + 1, ManifestDigest::new([0xEE; 32]));
    tx.world
        .smart_contract_state
        .insert(pin_expiry_key(second.0, &second.1), Vec::new());
    assert_eq!(due_pin_expiries(&tx, ends, Some(4)).unwrap(), [first]);
    assert_eq!(due_pin_expiries(&tx, ends + 1, Some(1)).unwrap(), [first]);
    assert_eq!(
        due_pin_expiries(&tx, ends + 1, Some(4)).unwrap(),
        [first, second]
    );
    // Only the predecessor rule treats a long backlog as corruption.
    assert!(due_pin_expiries(&tx, ends + 1, None).is_err());
}

/// The canonical bytes of the shared capacity declaration with another term.
fn capacity_term(valid_from: u64, valid_until: u64) -> Vec<u8> {
    let mut declaration = sample_capacity_declaration();
    declaration.valid_from = valid_from;
    declaration.valid_until = valid_until;
    norito::encode_canonical(&declaration).unwrap()
}

/// One fully used window of the shared provider, reported by its independent meter.
fn full_window(window: (u64, u64), uptime_bps: u32, nonce: u64) -> RecordCapacityTelemetry {
    let declaration = sample_capacity_declaration();
    let gib = declaration.committed_capacity_gib;
    RecordCapacityTelemetry {
        record: CapacityTelemetryRecord::new(
            ProviderId::new(declaration.provider_id),
            window.0,
            window.1,
            gib,
            gib,
            gib,
            0,
            0,
            uptime_bps,
            10_000,
            0,
            0,
            0,
            0,
            0,
        )
        .with_nonce(nonce),
    }
}

fn metered_state() -> State {
    let mut state = reliability_state();
    seed_sorafs_permissions(&mut state, &bob());
    state.gov.sorafs_telemetry.submitters.push(bob());
    state
}

#[test]
fn sorafs_reliability_metering_continues_across_a_declaration_renewal() {
    let state = metered_state();
    let mut block = state.block(block_header_at_epoch(100));
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (provider, declaration) = sample_capacity_record();
    let committed = u128::from(declaration.committed_capacity_gib);
    register_governed_capacity_declaration(&mut tx, &alice(), declaration).unwrap();
    let renew = |tx: &mut StateTransaction<'_, '_>| {
        // The renewal keeps the bond above the requirement metering just raised.
        let mut credit = tx
            .world
            .provider_credit_ledger
            .get(&provider)
            .unwrap()
            .clone();
        credit.required_bond = Quantity::zero();
        tx.world.provider_credit_ledger.insert(provider, credit);
        RegisterCapacityDeclaration {
            declaration: capacity_term(0, 2_000_000_000),
        }
        .execute(&alice(), tx)
        .unwrap();
    };
    for (nonce, start) in [(1, 0), (2, 10)] {
        full_window((start, start + 10), 10_000, nonce)
            .execute(&bob(), &mut tx)
            .unwrap();
    }
    renew(&mut tx);
    full_window((20, 30), 10_000, 3)
        .execute(&bob(), &mut tx)
        .expect("a renewal must not stop the meter");
    let totals = |tx: &StateTransaction<'_, '_>| {
        let ledger = tx.world.capacity_fee_ledger.get(&provider).unwrap();
        (ledger.total_declared_gib, ledger.total_utilised_gib)
    };
    let (declared, utilised) = totals(&tx);
    assert_eq!(utilised, 3 * committed);
    assert!(declared >= utilised);

    // The original rules could leave less declared than used. That heals by itself.
    let mut ledger = tx.world.capacity_fee_ledger.get(&provider).unwrap().clone();
    ledger.total_declared_gib = committed;
    tx.world.capacity_fee_ledger.insert(provider, ledger);
    full_window((30, 40), 10_000, 4)
        .execute(&bob(), &mut tx)
        .expect("an earlier renewal must not stop the meter forever");
    assert_eq!(totals(&tx), (4 * committed, 4 * committed));
}

#[test]
fn sorafs_reliability_a_lapsed_term_can_be_metered_again_but_a_hidden_gap_cannot() {
    let mut state = metered_state();
    state.gov.sorafs_telemetry.max_window_gap = std::time::Duration::from_secs(100);
    let provider = ProviderId::new(sample_capacity_declaration().provider_id);
    let mut block = state.block(block_header_at_epoch(20));
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    seed_governed_capacity_provider(&mut tx, provider, &alice(), Quantity::from(1_u32));
    RegisterCapacityDeclaration {
        declaration: capacity_term(0, 20),
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    full_window((0, 20), 10_000, 1)
        .execute(&bob(), &mut tx)
        .unwrap();
    let mut credit = tx
        .world
        .provider_credit_ledger
        .get(&provider)
        .unwrap()
        .clone();
    credit.required_bond = Quantity::zero();
    tx.world.provider_credit_ledger.insert(provider, credit);
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();

    let mut block = state.block(block_header_at_epoch(6_000));
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x52; Hash::LENGTH]));
    RegisterCapacityDeclaration {
        declaration: capacity_term(5_000, 100_000),
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    let hidden = full_window((5_101, 5_110), 10_000, 2)
        .execute(&bob(), &mut tx)
        .unwrap_err();
    assert!(smart_contract_error_message(&hidden).contains("gap"));
    full_window((5_000, 5_050), 10_000, 2)
        .execute(&bob(), &mut tx)
        .expect("time without a declaration is not a metering gap");
    full_window((5_151, 5_160), 10_000, 3)
        .execute(&bob(), &mut tx)
        .expect_err("a gap inside the term is still refused");
}

#[test]
fn sorafs_reliability_exhausted_credit_does_not_cancel_strikes_or_the_slash() {
    let mut state = metered_state();
    ProofHealthFixture::all_proofs(2, 1_000, 0).configure(&mut state);
    let mut block = state.block(block_header_at_epoch(100));
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (provider, declaration) = sample_capacity_record();
    register_governed_capacity_declaration(&mut tx, &alice(), declaration).unwrap();
    let credit = |tx: &StateTransaction<'_, '_>| {
        tx.world
            .provider_credit_ledger
            .get(&provider)
            .unwrap()
            .clone()
    };
    let bond = credit(&tx).bonded;
    assert!(credit(&tx).available_credit.is_zero());
    // Half the uptime still earns a fee, which this provider has no credit to pay.
    full_window((0, 50), 5_000, 1)
        .execute(&bob(), &mut tx)
        .unwrap();
    assert_eq!(credit(&tx).under_delivery_strikes, 1);
    assert_eq!(credit(&tx).bonded, bond);
    full_window((50, 100), 5_000, 2)
        .execute(&bob(), &mut tx)
        .unwrap();
    let after = credit(&tx);
    assert!(
        after.bonded < bond,
        "an unpaid provider must still be slashed"
    );
    assert_eq!(after.bonded.checked_add(&after.slashed).unwrap(), bond);
    assert!(after.available_credit.is_zero());
    let ledger = tx.world.capacity_fee_ledger.get(&provider).unwrap();
    assert!(
        !ledger.storage_fee.is_zero(),
        "the full charge stays recorded"
    );
}

#[test]
fn sorafs_reliability_only_the_owner_can_start_the_declaration_scan() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, ..) = seed_completed_recovery_placement(&mut tx);
    let stored = tx
        .world
        .capacity_declarations
        .get(&providers[0])
        .unwrap()
        .clone();
    let mut rotated = validate_stored_capacity_declaration(&stored, "assigned").unwrap();
    rotated.stake.pool_id[0] ^= 1;
    let declare = RegisterCapacityDeclaration {
        declaration: norito::encode_canonical(&rotated).unwrap(),
    };
    let stranger = declare.clone().execute(&bob(), &mut tx).unwrap_err();
    assert!(smart_contract_error_message(&stranger).contains("is owned by"));
    let owner = declare.execute(&alice(), &mut tx).unwrap_err();
    assert!(!smart_contract_error_message(&owner).contains("is owned by"));
}

#[test]
fn sorafs_reliability_a_provider_in_default_keeps_its_copies_and_gets_no_new_one() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, _) = seed_completed_recovery_placement(&mut tx);
    let spares = seed_recovery_spares(&mut tx, 2);
    let under_bonded = |tx: &mut StateTransaction<'_, '_>, id: ProviderId| {
        let mut credit = provider_credit_nanos(id, 0, 1);
        credit.required_bond = xor_quantity_nanos(2);
        tx.world.provider_credit_ledger.insert(id, credit);
    };
    let in_default = |tx: &mut StateTransaction<'_, '_>, id: ProviderId| {
        let owner = tx.world.provider_owners.get(&id).unwrap().clone();
        super::sorafs_reserve::seed_verified_provider_bond_for_test(
            tx,
            id,
            &owner,
            1,
            Quantity::from(1_u32),
        )
        .unwrap();
        super::sorafs_reserve::seed_provider_default_for_test(tx, id).unwrap();
    };
    // Every remaining holder is out of standing: the copies stay usable recovery sources.
    under_bonded(&mut tx, providers[1]);
    in_default(&mut tx, providers[2]);
    let ticket = "REP-STANDING-1";
    seed_escalated_recovery_ticket(&mut tx, ticket, [0xA6; 32], providers[0]);
    let first = plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap();
    let chosen = planned_spare(&first);
    let other = *spares.iter().find(|id| **id != chosen).unwrap();

    under_bonded(&mut tx, chosen);
    let second = plan_replication_recovery(tx.world(), &alice(), ticket, 5_000).unwrap();
    assert_eq!(planned_spare(&second), other);
    first
        .execute(&alice(), &mut tx)
        .expect_err("an order planned before the default is refused");
    in_default(&mut tx, other);
    plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
        .expect_err("no spare is in good standing");

    // The original holder has no room left, so one fresh provider is the only candidate.
    seed_recovery_spares(&mut tx, 1);
    let selected = reliability::select(&tx, &pin, 5);
    let error = selected.expect_err("only one provider may still take new copies");
    assert!(smart_contract_error_message(&error).contains("found 1"));
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_retirement_frees_a_name_and_a_pending_request_holds_it() {
    let mut state = reliability_state();
    let council = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut state,
        1,
        vec![council_approval_signer("council-a", &council, 0, None)],
    );
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    seed_recycling_providers(&mut tx);
    let named = |seed| RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(seed),
        alias: Some(alias_binding_for(
            manifest_digest_for_seed(seed),
            "sora",
            "docs",
            5,
            default_policy().retention_epoch,
        )),
        successor_of: None,
    };
    let approve = |tx: &mut StateTransaction<'_, '_>, digest: ManifestDigest| {
        let record = tx.world.pin_manifests.get(&digest).unwrap().clone();
        ApprovePinManifest {
            digest,
            council_envelope: Some(build_envelope(&record, &council).0),
            council_envelope_digest: None,
        }
        .execute(&alice(), tx)
        .unwrap();
    };
    named(0xAA).execute(&alice(), &mut tx).unwrap();
    named(0xBB)
        .execute(&alice(), &mut tx)
        .expect_err("a request that waits for approval holds its name");
    approve(&mut tx, default_digest());
    named(0xBB)
        .execute(&alice(), &mut tx)
        .expect_err("a live manifest holds its name");
    RetirePinManifest {
        digest: default_digest(),
        reason: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    named(0xBB)
        .execute(&alice(), &mut tx)
        .expect("the next version takes the name while the old record is retained");
    approve(&mut tx, second_digest());
    let holder = tx
        .world
        .manifest_aliases
        .get(&ManifestAliasId::from(&default_alias_binding()))
        .unwrap();
    assert!(holder.targets_manifest(&second_digest()));
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_repeating_an_approval_leaves_the_alias_binding_alone() {
    let mut state = reliability_state();
    let council = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut state,
        1,
        vec![council_approval_signer("council-a", &council, 0, None)],
    );
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    seed_recycling_providers(&mut tx);
    RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        alias: Some(default_alias_binding()),
        successor_of: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    let record = tx
        .world
        .pin_manifests
        .get(&default_digest())
        .unwrap()
        .clone();
    ApprovePinManifest {
        digest: default_digest(),
        council_envelope: Some(build_envelope(&record, &council).0),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    let expiry = 50_000;
    BindManifestAlias {
        digest: default_digest(),
        binding: alias_binding_for(default_digest(), "sora", "docs", 5, expiry),
        bound_epoch: 5,
        expiry_epoch: expiry,
    }
    .execute(&alice(), &mut tx)
    .unwrap();
    let id = ManifestAliasId::from(&default_alias_binding());
    let bound = tx.world.manifest_aliases.get(&id).unwrap().clone();
    ApprovePinManifest {
        digest: default_digest(),
        council_envelope: None,
        council_envelope_digest: None,
    }
    .execute(&bob(), &mut tx)
    .expect("an exact repetition stays accepted");
    assert_eq!(tx.world.manifest_aliases.get(&id), Some(&bound));
    assert_eq!(bound.expiry_epoch, expiry);
}

#[test]
fn sorafs_reliability_only_the_owner_adds_a_successor() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    seed_recycling_providers(&mut tx);
    let register = |seed, successor_of| RegisterPinManifest {
        manifest_payload: manifest_payload_for_seed(seed),
        alias: None,
        successor_of,
    };
    register(0xAA, None).execute(&alice(), &mut tx).unwrap();
    let successor = register(0xBB, Some(default_digest()));
    let error = successor.clone().execute(&bob(), &mut tx).unwrap_err();
    assert!(smart_contract_error_message(&error).contains("belongs to another account"));
    successor.execute(&alice(), &mut tx).unwrap();
    assert_eq!(
        read_pin_lineage(tx.world(), &default_digest())
            .unwrap()
            .unwrap()
            .direct_successor_count,
        1
    );
}

fn readmit(tx: &mut StateTransaction<'_, '_>, id: ProviderId, lifetime: core::ops::Range<u64>) {
    let owner = tx.world.provider_owners.get(&id).unwrap().clone();
    seed_admission_for_test(tx, id, &owner, lifetime);
}

/// Enact the next council policy as Parliament would.
fn rotate_council(
    tx: &mut StateTransaction<'_, '_>,
    change: impl FnOnce(&mut ProviderAdmissionCouncilPolicyV1),
) {
    let previous = crate::query::provider_admission::read_policy(tx.world())
        .unwrap()
        .expect("a council policy");
    let mut next = previous.clone();
    next.revision += 1;
    next.predecessor_policy_digest = Some(previous.canonical_digest().unwrap());
    change(&mut next);
    enact_for_test(
        &ProviderAdmissionGovernanceActionV1::ConfigureCouncil(
            norito::encode_canonical(&next).unwrap(),
        ),
        tx,
    );
}

#[test]
fn sorafs_reliability_only_a_currently_admitted_provider_gets_a_new_copy() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    // The original holders have no room left, so every pick comes from the four spares.
    let (_, pin, _) = seed_completed_recovery_placement(&mut tx);
    let spares = seed_recovery_spares(&mut tx, 4);
    let pick = |tx: &StateTransaction<'_, '_>| reliability::select(tx, &pin, 5).unwrap();
    let stranger = AccountId::new(checked_ed25519_keypair().public_key().clone());

    // The lifetime includes its first second and excludes its last.
    for (name, lifetime) in [("expired", 1..5), ("not yet issued", 6..100)] {
        let victim = pick(&tx)[0];
        readmit(&mut tx, victim, lifetime);
        assert!(!pick(&tx).contains(&victim), "{name}");
        readmit(&mut tx, victim, 5..6);
        assert!(pick(&tx).contains(&victim), "{name}: admitted again");
    }
    let victim = pick(&tx)[0];
    seed_admission_for_test(&mut tx, victim, &stranger, 1..100);
    assert!(!pick(&tx).contains(&victim), "admitted for another owner");
    readmit(&mut tx, victim, 1..100);
    let head = |id| {
        iroha_data_model::sorafs::provider_admission::history::admission_history_path(
            Some(id),
            iroha_data_model::sorafs::provider_admission::history::AdmissionHistoryPathV1::Head,
        )
    };
    let retained = tx
        .world
        .smart_contract_state
        .get(&head(victim))
        .unwrap()
        .clone();
    tx.world.smart_contract_state.remove(head(victim));
    assert!(!pick(&tx).contains(&victim), "never admitted");

    // Damaged evidence is an error. Skipping it would hide the corruption behind a placement.
    tx.world
        .smart_contract_state
        .insert(head(victim), vec![0xFF; 8]);
    let damaged = reliability::select(&tx, &pin, 5).unwrap_err();
    assert!(
        damaged
            .to_string()
            .contains("cannot read the native admission")
    );
    assert!(!tx.is_execution_deferred());
    tx.world.smart_contract_state.insert(head(victim), retained);

    // A pause stops admissions being granted. It does not withdraw one.
    let before = pick(&tx);
    rotate_council(&mut tx, |policy| policy.paused = true);
    rotate_council(&mut tx, |policy| policy.paused = false);
    assert_eq!(pick(&tx), before);
    // A new council has to admit every provider again.
    rotate_council(&mut tx, |policy| {
        policy.trusted_signers = vec![raw(&key(0x46))];
    });
    let none = reliability::select(&tx, &pin, 5).unwrap_err();
    assert!(smart_contract_error_message(&none).contains("found 0"));
    for id in &spares[..3] {
        readmit(&mut tx, *id, 1..100);
    }
    let mut renewed = spares[..3].to_vec();
    renewed.sort_unstable();
    assert_eq!(pick(&tx), renewed);
    reliability::validate_index(tx.world()).unwrap();
}

#[test]
fn sorafs_reliability_a_revoked_provider_gets_no_paid_slot_and_completes_none() {
    let state = with_reliability(make_state_with_completion_anchor());
    let mut block = state.block(iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        Some(completion_anchor_hash()),
        None,
        5_000,
        0,
    ));
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let (providers, pin, _) = seed_completed_recovery_placement(&mut tx);
    seed_recovery_spares(&mut tx, 2);
    let ticket = "REP-REVOKED-1";
    seed_escalated_recovery_ticket(&mut tx, ticket, [0xA7; 32], providers[0]);
    let plan = |tx: &StateTransaction<'_, '_>| {
        plan_replication_recovery(tx.world(), &alice(), ticket, 5_000)
    };
    let first = plan(&tx).unwrap();
    let chosen = planned_spare(&first);

    // An issuer need not use the planner, so issuance applies the same rule.
    readmit(&mut tx, chosen, 1..5);
    assert_ne!(planned_spare(&plan(&tx).unwrap()), chosen);
    let refused = first.clone().execute(&alice(), &mut tx).unwrap_err();
    assert!(smart_contract_error_message(&refused).contains("no current native admission"));
    assert!(tx.world.replication_orders.get(&first.order_id).is_none());

    // Peers could not read from an unadmitted survivor either.
    readmit(&mut tx, chosen, 1..100);
    for survivor in &providers[1..] {
        readmit(&mut tx, *survivor, 1..5);
    }
    assert!(
        smart_contract_error_message(&plan(&tx).unwrap_err())
            .contains("no eligible completed recovery source")
    );
    for survivor in &providers[1..] {
        readmit(&mut tx, *survivor, 1..100);
    }
    assert_eq!(plan(&tx).unwrap(), first);
    first.clone().execute(&alice(), &mut tx).unwrap();
    let issued = tx
        .world
        .replication_orders
        .get(&first.order_id)
        .unwrap()
        .clone();

    // The council withdraws the spare after the ledger charged it.
    let policy = crate::query::provider_admission::read_policy(tx.world())
        .unwrap()
        .unwrap();
    let owner = tx.world.provider_owners.get(&chosen).unwrap().clone();
    let envelope = seed_admission_for_test(&mut tx, chosen, &owner, 1..100);
    let revocation = revocation_of(&policy, &envelope, &key(0x45));
    enact_for_test(
        &ProviderAdmissionGovernanceActionV1::Revoke(
            norito::encode_canonical(&revocation).unwrap(),
        ),
        &mut tx,
    );
    let complete = CompleteReplicationOrder {
        order_id: first.order_id,
        provider_id: chosen,
        completion_epoch: 5,
        expected_authority: tx
            .world
            .provider_ingest_completion_authorities
            .get(&chosen)
            .unwrap()
            .clone(),
        expected_assignment_revision: 1,
        finalized_anchor: completion_anchor(),
    };
    let refused = complete.clone().execute(&owner, &mut tx).unwrap_err();
    assert!(smart_contract_error_message(&refused).contains("no current native admission"));
    assert_eq!(
        tx.world.replication_orders.get(&first.order_id),
        Some(&issued)
    );
    // Its charged rows stay valid: a revocation must never stop a node from restoring.
    reliability::validate_index(tx.world()).unwrap();
    assert!(
        !reliability::recovery::source_candidates(tx.world(), &pin, &issued, chosen, 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sorafs_reliability_a_local_decode_shortage_defers_the_admission_check() {
    let state = reliability_state();
    let mut block = state.block(block_header());
    let mut tx = block.transaction_for_fastpq_testing(Hash::prehashed([0x51; Hash::LENGTH]));
    let provider = seed_recovery_spares(&mut tx, 1)[0];
    assert!(reliability::executed_admission(&tx)(provider).unwrap());
    assert!(!tx.is_execution_deferred());
    let tiny = norito::DecodeLimits::new(1, 1, 1, 1, 64);
    norito::with_decode_limits_scope(tiny, || reliability::executed_admission(&tx)(provider))
        .expect_err("this node cannot decode the head");
    assert!(
        tx.is_execution_deferred(),
        "a local shortage must not become a rejection"
    );
}
