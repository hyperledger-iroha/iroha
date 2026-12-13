// Regression tests for the governed SoraFS reliability successor.
fn reliability_state() -> State {
    let state = make_state();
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
    let mut completed = pending.clone();
    for provider in &providers {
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
                completion_epoch: 5,
                assignment_revision: 1,
                completion_authority: authority,
                finalized_anchor: ProviderIngestFinalizedAnchorV1 {
                    height: 1,
                    block_hash: [1; 32],
                },
            });
    }
    completed.status = ReplicationOrderStatus::Completed(5);
    reliability::update(tx.world(), &pin, Some(&pending), Some(&completed))
        .unwrap()
        .apply(tx);
    tx.world.replication_orders.insert(id, completed.clone());
    (providers, pin, completed)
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
            assert!(smart_contract_error_message(&err).contains("after the original copy"));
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
        let assigned = |issue: &IssueReplicationOrder| {
            let payload = decode_canonical_with_limits::<ReplicationOrderV1>(
                &issue.order_payload,
                REPLICATION_ORDER_DECODE_LIMITS,
            )
            .unwrap();
            ProviderId::new(payload.assignments[0].provider_id)
        };
        let manual = plan_replication_recovery(tx.world(), &alice(), ticket, 7_000)?;
        let first = assigned(&manual);
        let alternative = plan(&mut |id| Ok(id != first && id != providers[1]))?;
        assert!(spares.contains(&assigned(&alternative)));
        assert_ne!(first, assigned(&alternative));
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
    assert!(
        tx.world
            .smart_contract_state
            .get(&loss)
            .is_some_and(Vec::is_empty)
    );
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
    reliability::validate_index(tx.world()).unwrap();
    tx.world.smart_contract_state.remove(loss.clone());
    assert!(routing_loss(tx.world(), &pin, &expired).is_err());
    assert!(reliability::validate_index(tx.world()).is_err());
    tx.world.smart_contract_state.insert(loss, Vec::new());
    // Even a different ticket cannot automatically retry the same original
    // slot. An authorized manual replacement remains possible after expiry.
    plan_replication_recovery(tx.world(), &alice(), "REP-RETRY", epoch * 1_000).unwrap();
    let retry = reliability::recovery::plan_for_authorized_loss(
        tx.world(),
        &alice(),
        "REP-RETRY",
        (*pin.digest.as_bytes(), *providers[0].as_bytes()),
        5_000,
        epoch * 1_000,
        &mut |_| Ok(true),
    )
    .unwrap_err();
    assert!(smart_contract_error_message(&retry).contains("previously replaced"));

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
    assert!(smart_contract_error_message(&err).contains("after the original copy"));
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
    // It releases only its pending marker, with no supplemental charge.
    let mut single = pin.clone();
    single.policy.min_replicas = 1;
    let ordinary = reliability::update(tx.world(), &single, Some(&active), None).unwrap();
    assert_eq!(ordinary.removals.len(), 1);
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
