//! Authoritative `SoraCloud` agent-apartment ledger transition tests.
use super::*;

#[test]
fn agent_apartment_deploy_rejects_lease_height_overflow_without_state() -> Result<(), eyre::Report>
{
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let manifest = sample_agent_manifest_with_capabilities("overflow_agent", &[]);
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    let error = iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: manifest.clone(),
        lease_blocks: u64::MAX,
        autonomy_budget_units: 1,
        provenance: agent_deploy_provenance(manifest, u64::MAX, 1),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("an exact lease term must not be truncated at u64::MAX");
    assert_invalid_parameter_contains(&(error), "lease expiry height overflowed");
    assert!(
        stx.world
            .soracloud_agent_apartments
            .get("overflow_agent")
            .is_none()
    );
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        0,
        "a rejected deployment must not consume authoritative audit state"
    );
    Ok(())
}

#[test]
fn agent_apartment_renew_rejects_lease_height_overflow_without_mutation() -> Result<(), eyre::Report>
{
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let manifest = sample_agent_manifest_with_capabilities("overflow_agent", &[]);
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 1,
        provenance: agent_deploy_provenance(manifest, 120, 1),
    })
    .execute(&ALICE_ID, &mut stx)?;

    let apartment_name: iroha_model_base::name::Name =
        "overflow_agent".parse().expect("valid apartment name");
    let before = stx
        .world
        .soracloud_agent_apartments
        .get("overflow_agent")
        .cloned()
        .expect("deployed apartment");
    let audit_count_before = stx
        .world
        .soracloud_agent_apartment_audit_events
        .iter()
        .count();
    let payload = encode_agent_lease_renew_provenance_payload(apartment_name.as_ref(), u64::MAX)?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::RenewSoracloudAgentLease {
        apartment_name,
        lease_blocks: u64::MAX,
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("an exact renewal term must not be truncated at u64::MAX");
    assert_invalid_parameter_contains(&(error), "lease renewal expiry height overflowed");
    assert_eq!(
        stx.world.soracloud_agent_apartments.get("overflow_agent"),
        Some(&before),
        "a rejected renewal must leave the apartment record unchanged"
    );
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        audit_count_before,
        "a rejected renewal must not append an audit event"
    );
    Ok(())
}

#[test]
fn agent_text_helpers_preserve_free_form_bytes_and_reject_aliases() {
    assert_eq!(
        validate_agent_reason(" reason with intentional padding ")
            .expect("free-form reason must be preserved"),
        " reason with intentional padding "
    );
    assert!(validate_optional_agent_reason(Some(" \t ")).is_err());
    assert_eq!(
        parse_agent_capability_name("agent.autonomy.run").expect("canonical capability"),
        "agent.autonomy.run"
    );
    assert!(parse_agent_capability_name(" agent.autonomy.run").is_err());
    assert!(parse_agent_capability_name("cafe\u{301}").is_err());
    assert_eq!(
        parse_agent_mailbox_channel("ops.sync").expect("canonical channel"),
        "ops.sync"
    );
    assert!(parse_agent_mailbox_channel(" ops.sync").is_err());
    assert_eq!(
        validate_agent_mailbox_payload(" payload bytes ")
            .expect("free-form mailbox payload must be preserved"),
        " payload bytes "
    );
    assert!(validate_agent_mailbox_payload(" \n ").is_err());
    assert!(parse_agent_record_id("message_id", "worker:mail:1 ").is_err());
    assert_eq!(
        parse_agent_hash_like("artifact_hash", "hash:artifact#1").expect("canonical artifact hash"),
        "hash:artifact#1"
    );
    assert!(parse_agent_hash_like("artifact_hash", " hash:artifact#1").is_err());
    assert_eq!(
        parse_agent_run_label("nightly batch").expect("canonical run label"),
        "nightly batch"
    );
    assert!(parse_agent_run_label(" nightly batch").is_err());
    let canonical_json = "{\"a\":1,\"b\":2}";
    assert_eq!(
        parse_optional_agent_workflow_input_json(Some(canonical_json))
            .expect("canonical workflow JSON"),
        Some(canonical_json.to_owned())
    );
    for noncanonical_json in [
        " {\"a\":1,\"b\":2}",
        "{\"b\":2,\"a\":1}",
        "{\"a\": 1,\"b\":2}",
    ] {
        let error = parse_optional_agent_workflow_input_json(Some(noncanonical_json))
            .expect_err("workflow JSON aliases must fail closed");
        assert_invalid_parameter_contains(&(error), "canonical Norito JSON serialization");
    }
}

#[test]
fn agent_execute_paths_reject_pre_v1_text_rewrites_before_state_lookup() -> Result<(), eyre::Report>
{
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    let apartment_name: iroha_model_base::name::Name =
        "missing_agent".parse().expect("valid apartment name");
    let provenance_for = |payload: Vec<u8>| ManifestProvenance {
        signer: ALICE_KEYPAIR.public_key().clone(),
        signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
    };

    let policy_capability_payload = encode_agent_policy_revoke_provenance_payload(
        apartment_name.as_ref(),
        "agent.autonomy.run",
        None,
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::RevokeSoracloudAgentPolicy {
        apartment_name: apartment_name.clone(),
        capability: " agent.autonomy.run ".to_owned(),
        reason: None,
        provenance: provenance_for(policy_capability_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("padded capability must fail instead of verifying as its trimmed alias");
    assert_invalid_parameter_contains(&(error), "invalid capability");

    let policy_reason_payload = encode_agent_policy_revoke_provenance_payload(
        apartment_name.as_ref(),
        "agent.autonomy.run",
        None,
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::RevokeSoracloudAgentPolicy {
        apartment_name: apartment_name.clone(),
        capability: "agent.autonomy.run".to_owned(),
        reason: Some(" \t ".to_owned()),
        provenance: provenance_for(policy_reason_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("blank optional reason must fail instead of becoming None");
    assert_invalid_parameter_contains(&(error), "reason must not be empty");

    let mailbox_payload = encode_agent_message_send_provenance_payload(
        apartment_name.as_ref(),
        apartment_name.as_ref(),
        "ops.sync",
        "body",
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::EnqueueSoracloudAgentMessage {
        from_apartment: apartment_name.clone(),
        to_apartment: apartment_name.clone(),
        channel: " ops.sync ".to_owned(),
        payload: " body ".to_owned(),
        provenance: provenance_for(mailbox_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("padded channel must fail instead of verifying as its trimmed alias");
    assert_invalid_parameter_contains(&(error), "surrounding whitespace");

    let mailbox_payload = encode_agent_message_send_provenance_payload(
        apartment_name.as_ref(),
        apartment_name.as_ref(),
        "ops.sync",
        "body",
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::EnqueueSoracloudAgentMessage {
        from_apartment: apartment_name.clone(),
        to_apartment: apartment_name.clone(),
        channel: "ops.sync".to_owned(),
        payload: " body ".to_owned(),
        provenance: provenance_for(mailbox_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("free-form payload bytes must not be trimmed before verification");
    assert_invalid_parameter_contains(&(error), "signature verification failed");

    let ack_payload = encode_agent_message_ack_provenance_payload(
        apartment_name.as_ref(),
        "missing_agent:mail:1",
    )?;
    let error =
        iroha_data_model::isi::InstructionBox::from(isi::AcknowledgeSoracloudAgentMessage {
            apartment_name: apartment_name.clone(),
            message_id: " missing_agent:mail:1 ".to_owned(),
            provenance: provenance_for(ack_payload),
        })
        .execute(&ALICE_ID, &mut stx)
        .expect_err("padded message id must fail instead of looking up its trimmed alias");
    assert_invalid_parameter_contains(&(error), "whitespace");

    let artifact_payload = encode_agent_artifact_allow_provenance_payload(
        apartment_name.as_ref(),
        "hash:artifact#1",
        None,
    )?;
    let error =
        iroha_data_model::isi::InstructionBox::from(isi::AllowSoracloudAgentAutonomyArtifact {
            apartment_name: apartment_name.clone(),
            artifact_hash: " hash:artifact#1 ".to_owned(),
            provenance_hash: None,
            provenance: provenance_for(artifact_payload),
        })
        .execute(&ALICE_ID, &mut stx)
        .expect_err("padded artifact hash must fail instead of verifying as its trimmed alias");
    assert_invalid_parameter_contains(&(error), "whitespace");

    let autonomy_payload = encode_agent_autonomy_run_provenance_payload(
        apartment_name.as_ref(),
        "hash:artifact#1",
        None,
        1,
        "nightly",
        None,
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::RunSoracloudAgentAutonomy {
        apartment_name: apartment_name.clone(),
        artifact_hash: "hash:artifact#1".to_owned(),
        provenance_hash: None,
        budget_units: 1,
        run_label: " nightly ".to_owned(),
        workflow_input_json: None,
        provenance: provenance_for(autonomy_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("padded run label must fail instead of verifying as its trimmed alias");
    assert_invalid_parameter_contains(&(error), "surrounding whitespace");

    let noncanonical_workflow_json = "{ \"b\": 2, \"a\": 1 }";
    let canonical_workflow_json = "{\"a\":1,\"b\":2}";
    let autonomy_payload = encode_agent_autonomy_run_provenance_payload(
        apartment_name.as_ref(),
        "hash:artifact#1",
        None,
        1,
        "nightly",
        Some(canonical_workflow_json),
    )?;
    let error = iroha_data_model::isi::InstructionBox::from(isi::RunSoracloudAgentAutonomy {
        apartment_name: apartment_name.clone(),
        artifact_hash: "hash:artifact#1".to_owned(),
        provenance_hash: None,
        budget_units: 1,
        run_label: "nightly".to_owned(),
        workflow_input_json: Some(noncanonical_workflow_json.to_owned()),
        provenance: provenance_for(autonomy_payload),
    })
    .execute(&ALICE_ID, &mut stx)
    .expect_err("noncanonical workflow JSON must fail even when its canonical form was signed");
    assert_invalid_parameter_contains(&(error), "canonical Norito JSON serialization");

    let error =
        iroha_data_model::isi::InstructionBox::from(isi::RecordSoracloudAgentAutonomyExecution {
            apartment_name,
            run_id: " missing_agent:autonomy:1 ".to_owned(),
            process_generation: 1,
            succeeded: true,
            result_commitment: Hash::new(b"unused-result"),
            service_name: None,
            service_version: None,
            handler_name: None,
            runtime_receipt_id: None,
            journal_artifact_hash: None,
            checkpoint_artifact_hash: None,
            error: None,
        })
        .execute(&ALICE_ID, &mut stx)
        .expect_err("padded run id must fail instead of looking up its trimmed alias");
    assert_invalid_parameter_contains(&(error), "whitespace");
    assert!(stx.world.soracloud_agent_apartments.iter().next().is_none());
    assert!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .next()
            .is_none()
    );
    Ok(())
}

#[test]
fn agent_apartment_lifecycle_instructions_record_authoritative_state() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let manifest = sample_agent_manifest_with_capabilities("ops_agent", &["agent.autonomy.run"]);
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 500,
        provenance: agent_deploy_provenance(manifest, 120, 500),
    })
    .execute(&ALICE_ID, &mut stx)?;
    let apartment_name: iroha_model_base::name::Name = "ops_agent".parse().expect("valid");
    let renew_payload = encode_agent_lease_renew_provenance_payload(apartment_name.as_ref(), 60)
        .expect("renew payload");
    iroha_data_model::isi::InstructionBox::from(isi::RenewSoracloudAgentLease {
        apartment_name: apartment_name.clone(),
        lease_blocks: 60,
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &renew_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let restart_reason = " manual-restart ";
    let restart_payload =
        encode_agent_restart_provenance_payload(apartment_name.as_ref(), restart_reason)
            .expect("restart payload");
    iroha_data_model::isi::InstructionBox::from(isi::RestartSoracloudAgentApartment {
        apartment_name: apartment_name.clone(),
        reason: restart_reason.to_string(),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &restart_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let revoke_reason = " manual-review ";
    let revoke_payload = encode_agent_policy_revoke_provenance_payload(
        apartment_name.as_ref(),
        "agent.autonomy.run",
        Some(revoke_reason),
    )
    .expect("revoke payload");
    iroha_data_model::isi::InstructionBox::from(isi::RevokeSoracloudAgentPolicy {
        apartment_name: apartment_name.clone(),
        capability: "agent.autonomy.run".to_string(),
        reason: Some(revoke_reason.to_string()),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &revoke_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_agent_apartments()
        .get("ops_agent")
        .expect("apartment record");
    assert_eq!(record.restart_count, 1);
    assert_eq!(record.process_generation, 2);
    assert_eq!(record.last_restart_reason.as_deref(), Some(restart_reason));
    assert!(
        record
            .revoked_policy_capabilities
            .contains("agent.autonomy.run"),
        "policy capability should be revoked"
    );
    let audit_actions = world
        .soracloud_agent_apartment_audit_events()
        .iter()
        .map(|(_sequence, event)| event.action)
        .collect::<Vec<_>>();
    assert_eq!(
        audit_actions,
        vec![
            SoraAgentApartmentActionV1::Deploy,
            SoraAgentApartmentActionV1::LeaseRenew,
            SoraAgentApartmentActionV1::Restart,
            SoraAgentApartmentActionV1::PolicyRevoked,
        ]
    );
    let policy_event = world
        .soracloud_agent_apartment_audit_events()
        .iter()
        .map(|(_sequence, event)| event)
        .find(|event| event.action == SoraAgentApartmentActionV1::PolicyRevoked)
        .expect("policy revoke audit event");
    assert_eq!(policy_event.reason.as_deref(), Some(revoke_reason));
    Ok(())
}
#[test]
fn agent_wallet_mailbox_and_autonomy_instructions_record_authoritative_state()
-> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let ops_manifest = sample_agent_manifest_with_capabilities(
        "ops_agent",
        &[
            "wallet.sign",
            "agent.mailbox.send",
            "agent.autonomy.allow",
            "agent.autonomy.run",
        ],
    );
    let worker_manifest =
        sample_agent_manifest_with_capabilities("worker_agent", &["agent.mailbox.receive"]);
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    let wallet_asset_definition_id: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc"
        .parse()
        .expect("canonical wallet asset definition");
    Register::asset_definition(AssetDefinition::numeric(
        wallet_asset_definition_id.clone(),
        "xor".to_string(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    ))
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: ops_manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 500,
        provenance: agent_deploy_provenance(ops_manifest, 120, 500),
    })
    .execute(&ALICE_ID, &mut stx)?;
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: worker_manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 250,
        provenance: agent_deploy_provenance(worker_manifest, 120, 250),
    })
    .execute(&ALICE_ID, &mut stx)?;
    let ops_name: iroha_model_base::name::Name = "ops_agent".parse().expect("valid");
    let worker_name: iroha_model_base::name::Name = "worker_agent".parse().expect("valid");
    let wallet_amount: Quantity = "0.001".parse().expect("wallet amount");
    let wallet_request_id = "ops-wallet-request-1";
    let wallet_spend_payload = encode_agent_wallet_spend_provenance_payload(
        ops_name.as_ref(),
        wallet_request_id,
        "61CtjvNd9T3THAR65GsMVHr82Bjc",
        &wallet_amount,
    )
    .expect("wallet spend payload");
    let wallet_spend_instruction =
        iroha_data_model::isi::InstructionBox::from(isi::RequestSoracloudAgentWalletSpend {
            apartment_name: ops_name.clone(),
            request_id: wallet_request_id.to_owned(),
            asset_definition: "61CtjvNd9T3THAR65GsMVHr82Bjc".to_string(),
            amount: wallet_amount.clone(),
            provenance: ManifestProvenance {
                signer: ALICE_KEYPAIR.public_key().clone(),
                signature: checked_signature(ALICE_KEYPAIR.private_key(), &wallet_spend_payload),
            },
        });
    wallet_spend_instruction
        .clone()
        .execute(&ALICE_ID, &mut stx)?;
    let audit_count_after_request = stx
        .world
        .soracloud_agent_apartment_audit_events
        .iter()
        .count();
    let pending_replay_error = wallet_spend_instruction
        .clone()
        .execute(&ALICE_ID, &mut stx)
        .expect_err("pending wallet request ID replay must fail closed");
    assert_invalid_parameter_contains(&(pending_replay_error), "has already been used");
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        audit_count_after_request,
        "rejected pending replay must not append an audit event"
    );
    let wallet_approve_payload =
        encode_agent_wallet_approve_provenance_payload(ops_name.as_ref(), wallet_request_id)
            .expect("wallet approve payload");
    iroha_data_model::isi::InstructionBox::from(isi::ApproveSoracloudAgentWalletSpend {
        apartment_name: ops_name.clone(),
        request_id: wallet_request_id.to_owned(),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &wallet_approve_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let audit_count_after_approval = stx
        .world
        .soracloud_agent_apartment_audit_events
        .iter()
        .count();
    let historical_replay_error = wallet_spend_instruction
        .execute(&ALICE_ID, &mut stx)
        .expect_err("approved wallet request ID replay must fail closed");
    assert_invalid_parameter_contains(&(historical_replay_error), "has already been used");
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        audit_count_after_approval,
        "rejected historical replay must not append an audit event"
    );
    let mailbox_payload = " rotate-key-42 ";
    let message_send_payload = encode_agent_message_send_provenance_payload(
        ops_name.as_ref(),
        worker_name.as_ref(),
        "ops.sync",
        mailbox_payload,
    )
    .expect("message send payload");
    iroha_data_model::isi::InstructionBox::from(isi::EnqueueSoracloudAgentMessage {
        from_apartment: ops_name.clone(),
        to_apartment: worker_name.clone(),
        channel: "ops.sync".to_string(),
        payload: mailbox_payload.to_string(),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &message_send_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let message_ack_payload =
        encode_agent_message_ack_provenance_payload(worker_name.as_ref(), "worker_agent:mail:5")
            .expect("message ack payload");
    iroha_data_model::isi::InstructionBox::from(isi::AcknowledgeSoracloudAgentMessage {
        apartment_name: worker_name.clone(),
        message_id: "worker_agent:mail:5".to_string(),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &message_ack_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let artifact_allow_payload = encode_agent_artifact_allow_provenance_payload(
        ops_name.as_ref(),
        "hash:artifact#1",
        Some("hash:prov#1"),
    )
    .expect("artifact allow payload");
    iroha_data_model::isi::InstructionBox::from(isi::AllowSoracloudAgentAutonomyArtifact {
        apartment_name: ops_name.clone(),
        artifact_hash: "hash:artifact#1".to_string(),
        provenance_hash: Some("hash:prov#1".to_string()),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &artifact_allow_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let canonical_workflow_input_json =
        "{\"inputs\":{\"messages\":[{\"content\":\"nightly-batch-1\",\"role\":\"user\"}]}}";
    let autonomy_run_payload = encode_agent_autonomy_run_provenance_payload(
        ops_name.as_ref(),
        "hash:artifact#1",
        Some("hash:prov#1"),
        120,
        "nightly-batch-1",
        Some(canonical_workflow_input_json),
    )
    .expect("autonomy run payload");
    iroha_data_model::isi::InstructionBox::from(isi::RunSoracloudAgentAutonomy {
        apartment_name: ops_name,
        artifact_hash: "hash:artifact#1".to_string(),
        provenance_hash: Some("hash:prov#1".to_string()),
        budget_units: 120,
        run_label: "nightly-batch-1".to_string(),
        workflow_input_json: Some(canonical_workflow_input_json.to_string()),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &autonomy_run_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    let mut restored = crate::state::deserialize::decode_world_component_for_testing(&state.world)
        .expect("restore signed wallet IDs after manual approval");
    let mut approval = restored
        .soracloud_agent_apartment_audit_events
        .view()
        .get(&4)
        .expect("manual wallet approval")
        .clone();
    approval.request_id = Some("different-request".to_owned());
    restored
        .soracloud_agent_apartment_audit_events
        .insert(approval.sequence, approval);
    let error = crate::state::deserialize::decode_world_component_for_testing(&restored)
        .err()
        .expect("manual approval must name its exact pending spend");
    assert!(
        error.to_string().contains("exact pending request"),
        "{error}"
    );
    let view = state.view();
    let world = view.world();
    let ops_record = world
        .soracloud_agent_apartments()
        .get("ops_agent")
        .expect("ops apartment");
    assert!(ops_record.pending_wallet_requests.is_empty());
    assert_eq!(
        ops_record
            .wallet_daily_spend
            .get("61CtjvNd9T3THAR65GsMVHr82Bjc:0")
            .expect("wallet day aggregate")
            .spent,
        wallet_amount
    );
    assert_eq!(ops_record.autonomy_budget_remaining_units, 380);
    assert_eq!(ops_record.autonomy_run_history.len(), 1);
    assert_eq!(
        ops_record.autonomy_run_history[0]
            .workflow_input_json
            .as_deref(),
        Some(canonical_workflow_input_json)
    );
    let autonomy_event = world
        .soracloud_agent_apartment_audit_events()
        .get(&ops_record.autonomy_run_history[0].approved_sequence)
        .expect("autonomy audit event");
    assert_eq!(
        autonomy_event.payload_hash,
        Some(Hash::new(canonical_workflow_input_json.as_bytes()))
    );
    assert_eq!(ops_record.checkpoint_count, 1);
    assert_eq!(ops_record.last_checkpoint_sequence, Some(8));
    assert_eq!(ops_record.artifact_allowlist.len(), 1);
    let mailbox_event = world
        .soracloud_agent_apartment_audit_events()
        .iter()
        .map(|(_sequence, event)| event)
        .find(|event| event.action == SoraAgentApartmentActionV1::MessageEnqueued)
        .expect("mailbox enqueue audit event");
    assert_eq!(
        mailbox_event.payload_hash,
        Some(Hash::new(mailbox_payload.as_bytes()))
    );
    let worker_record = world
        .soracloud_agent_apartments()
        .get("worker_agent")
        .expect("worker apartment");
    assert!(worker_record.mailbox_queue.is_empty());
    assert_eq!(
        world
            .soracloud_agent_apartment_audit_events()
            .iter()
            .count(),
        8
    );
    Ok(())
}
#[test]
fn wallet_approval_rechecks_rebound_limit_and_restores_historical_selection()
-> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let mut state_block = state.block(initial_soracloud_header(&state, 2));
    let mut stx = state_block.transaction();
    let mut manifest = sample_agent_manifest_with_capabilities("wallet_agent", &["wallet.sign"]);
    let asset = manifest.spend_limits[0].asset_definition.clone();
    let id: AssetDefinitionId = asset.parse().expect("canonical asset");
    Register::asset_definition(AssetDefinition::numeric(
        id.clone(),
        "xor".to_owned(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    ))
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
    let alias: iroha_data_model::asset::AssetDefinitionAlias = "usd#lease".parse().expect("alias");
    manifest.spend_limits.swap(0, 1);
    manifest.spend_limits[0].asset_definition = alias.to_string();
    let strict = manifest.spend_limits[0].clone();
    let amount: Quantity = "0.003".parse().expect("wallet amount");
    assert!(amount > strict.max_per_tx && amount < strict.max_per_day);
    assert!(amount <= manifest.spend_limits[1].max_per_tx);
    let name = manifest.apartment_name.clone();
    isi::DeploySoracloudAgentApartment {
        manifest: manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 500,
        provenance: agent_deploy_provenance(manifest, 120, 500),
    }
    .execute(&ALICE_ID, &mut stx)?;
    let request_id = "alias-request";
    let payload =
        encode_agent_wallet_spend_provenance_payload(name.as_ref(), request_id, &asset, &amount)?;
    isi::RequestSoracloudAgentWalletSpend {
        apartment_name: name.clone(),
        request_id: request_id.to_owned(),
        asset_definition: asset.clone(),
        amount,
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
        },
    }
    .execute(&ALICE_ID, &mut stx)?;
    let payload = encode_agent_wallet_approve_provenance_payload(name.as_ref(), request_id)?;
    let approve = isi::ApproveSoracloudAgentWalletSpend {
        apartment_name: name.clone(),
        request_id: request_id.to_owned(),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
        },
    };
    stx.world
        .bind_asset_definition_alias(&id, &alias, None, None, 1)?;
    let err = approve
        .clone()
        .execute(&ALICE_ID, &mut stx)
        .expect_err("the newly applicable per-transaction bound must apply");
    assert_invariant_contains(&err, "exceeds max_per_tx");
    let apartment = stx
        .world
        .soracloud_agent_apartments
        .get(name.as_ref())
        .expect("wallet");
    assert!(apartment.pending_wallet_requests.contains_key(request_id));
    assert!(apartment.wallet_daily_spend.is_empty());
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        2
    );
    stx.world.clear_asset_definition_alias(&id);
    approve.execute(&ALICE_ID, &mut stx)?;
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    let mut restored = crate::state::deserialize::decode_world_component_for_testing(&state.world)
        .expect("the canonical limit permits the request and the later approval");
    let mut approval = restored
        .soracloud_agent_apartment_audit_events
        .view()
        .get(&3)
        .expect("wallet approval")
        .clone();
    approval.payload_hash = Some(wallet_limit_commitment(&asset, &strict));
    restored
        .soracloud_agent_apartment_audit_events
        .insert(3, approval);
    let error = crate::state::deserialize::decode_world_component_for_testing(&restored)
        .err()
        .expect("approval must satisfy the selected per-transaction bound");
    assert!(
        error.to_string().contains("per-transaction or daily limit"),
        "{error}"
    );
    Ok(())
}

#[test]
fn auto_approved_agent_wallet_request_id_cannot_be_replayed() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let manifest = sample_agent_manifest_with_capabilities(
        "auto_wallet_agent",
        &["wallet.sign", "wallet.auto_approve"],
    );
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    let asset_definition_id: AssetDefinitionId = "61CtjvNd9T3THAR65GsMVHr82Bjc"
        .parse()
        .expect("canonical wallet asset definition");
    Register::asset_definition(AssetDefinition::numeric(
        asset_definition_id,
        "xor".to_string(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    ))
    .execute(&SAMPLE_GENESIS_ACCOUNT_ID, &mut stx)?;
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 500,
        provenance: agent_deploy_provenance(manifest, 120, 500),
    })
    .execute(&ALICE_ID, &mut stx)?;
    let apartment_name: iroha_model_base::name::Name =
        "auto_wallet_agent".parse().expect("valid apartment name");
    let noncanonical_asset_definition = " 61CtjvNd9T3THAR65GsMVHr82Bjc";
    let noncanonical_request_id = "auto-wallet-request-whitespace";
    let noncanonical_amount: Quantity = "0.001".parse().expect("wallet amount");
    let noncanonical_payload = encode_agent_wallet_spend_provenance_payload(
        apartment_name.as_ref(),
        noncanonical_request_id,
        noncanonical_asset_definition,
        &noncanonical_amount,
    )
    .expect("wallet spend payload");
    let noncanonical_instruction =
        iroha_data_model::isi::InstructionBox::from(isi::RequestSoracloudAgentWalletSpend {
            apartment_name: apartment_name.clone(),
            request_id: noncanonical_request_id.to_owned(),
            asset_definition: noncanonical_asset_definition.to_owned(),
            amount: noncanonical_amount,
            provenance: ManifestProvenance {
                signer: ALICE_KEYPAIR.public_key().clone(),
                signature: checked_signature(ALICE_KEYPAIR.private_key(), &noncanonical_payload),
            },
        });
    let error = noncanonical_instruction
        .execute(&ALICE_ID, &mut stx)
        .expect_err("surrounding asset-definition whitespace must fail closed");
    assert_invalid_parameter_contains(&(error), "surrounding whitespace");
    let request_id = "auto-wallet-request-1";
    let amount: Quantity = "0.001".parse().expect("wallet amount");
    let payload = encode_agent_wallet_spend_provenance_payload(
        apartment_name.as_ref(),
        request_id,
        "61CtjvNd9T3THAR65GsMVHr82Bjc",
        &amount,
    )
    .expect("wallet spend payload");
    let instruction =
        iroha_data_model::isi::InstructionBox::from(isi::RequestSoracloudAgentWalletSpend {
            apartment_name,
            request_id: request_id.to_owned(),
            asset_definition: "61CtjvNd9T3THAR65GsMVHr82Bjc".to_owned(),
            amount,
            provenance: ManifestProvenance {
                signer: ALICE_KEYPAIR.public_key().clone(),
                signature: checked_signature(ALICE_KEYPAIR.private_key(), &payload),
            },
        });
    instruction.clone().execute(&ALICE_ID, &mut stx)?;
    let audit_count_after_approval = stx
        .world
        .soracloud_agent_apartment_audit_events
        .iter()
        .count();
    let error = instruction
        .execute(&ALICE_ID, &mut stx)
        .expect_err("auto-approved wallet request ID replay must fail closed");
    assert_invalid_parameter_contains(&(error), "has already been used");
    assert_eq!(
        stx.world
            .soracloud_agent_apartment_audit_events
            .iter()
            .count(),
        audit_count_after_approval,
        "rejected auto-approval replay must not append an audit event"
    );
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    crate::state::deserialize::decode_world_component_for_testing(&state.world)
        .expect("restore signed wallet IDs after automatic approval");
    Ok(())
}
#[test]
fn record_agent_autonomy_execution_is_exactly_once_and_audited() -> Result<(), eyre::Report> {
    let kura = Kura::blank_kura_for_testing();
    let state = state_with_initial_soracloud_permission(&kura)?;
    let ops_manifest = sample_agent_manifest_with_capabilities(
        "ops_agent",
        &["agent.autonomy.allow", "agent.autonomy.run"],
    );
    let block_header = initial_soracloud_header(&state, 2);
    let mut state_block = state.block(block_header);
    let mut stx = state_block.transaction();
    iroha_data_model::isi::InstructionBox::from(isi::DeploySoracloudAgentApartment {
        manifest: ops_manifest.clone(),
        lease_blocks: 120,
        autonomy_budget_units: 500,
        provenance: agent_deploy_provenance(ops_manifest, 120, 500),
    })
    .execute(&ALICE_ID, &mut stx)?;
    let apartment_name: iroha_model_base::name::Name = "ops_agent".parse().expect("valid");
    let artifact_allow_payload = encode_agent_artifact_allow_provenance_payload(
        apartment_name.as_ref(),
        "hash:artifact#1",
        Some("hash:prov#1"),
    )
    .expect("artifact allow payload");
    iroha_data_model::isi::InstructionBox::from(isi::AllowSoracloudAgentAutonomyArtifact {
        apartment_name: apartment_name.clone(),
        artifact_hash: "hash:artifact#1".to_string(),
        provenance_hash: Some("hash:prov#1".to_string()),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &artifact_allow_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let workflow_input_json = "{\"inputs\":\"nightly\"}";
    let autonomy_run_payload = encode_agent_autonomy_run_provenance_payload(
        apartment_name.as_ref(),
        "hash:artifact#1",
        Some("hash:prov#1"),
        120,
        "nightly",
        Some(workflow_input_json),
    )
    .expect("autonomy run payload");
    iroha_data_model::isi::InstructionBox::from(isi::RunSoracloudAgentAutonomy {
        apartment_name: apartment_name.clone(),
        artifact_hash: "hash:artifact#1".to_string(),
        provenance_hash: Some("hash:prov#1".to_string()),
        budget_units: 120,
        run_label: "nightly".to_string(),
        workflow_input_json: Some(workflow_input_json.to_string()),
        provenance: ManifestProvenance {
            signer: ALICE_KEYPAIR.public_key().clone(),
            signature: checked_signature(ALICE_KEYPAIR.private_key(), &autonomy_run_payload),
        },
    })
    .execute(&ALICE_ID, &mut stx)?;
    let approved_run = stx
        .world
        .soracloud_agent_apartments
        .get("ops_agent")
        .expect("ops apartment in transaction")
        .autonomy_run_history
        .last()
        .cloned()
        .expect("approved run");
    let result_commitment = Hash::new(b"ops-agent-runtime-result");
    let journal_artifact_hash = Hash::new(b"ops-agent-runtime-journal");
    let execution = isi::RecordSoracloudAgentAutonomyExecution {
        apartment_name: apartment_name.clone(),
        run_id: approved_run.run_id.clone(),
        process_generation: approved_run.approved_process_generation,
        succeeded: false,
        result_commitment,
        service_name: None,
        service_version: None,
        handler_name: None,
        runtime_receipt_id: None,
        journal_artifact_hash: Some(journal_artifact_hash),
        checkpoint_artifact_hash: None,
        error: Some("runtime materialization failed".to_owned()),
    };
    iroha_data_model::isi::InstructionBox::from(execution.clone()).execute(&ALICE_ID, &mut stx)?;
    let duplicate_error = iroha_data_model::isi::InstructionBox::from(execution)
        .execute(&ALICE_ID, &mut stx)
        .expect_err("one approved autonomy run cannot record a second outcome");
    assert!(
        duplicate_error
            .to_string()
            .contains("already has an authoritative execution")
    );
    stx.apply();
    state_block.commit_world_overlay_for_testing()?;
    let view = state.view();
    let world = view.world();
    let record = world
        .soracloud_agent_apartments()
        .get("ops_agent")
        .expect("ops apartment");
    let event = world
        .soracloud_agent_apartment_audit_events()
        .get(&record.last_active_sequence)
        .expect("execution audit event");
    assert_eq!(
        event.schema_version,
        iroha_data_model::soracloud::SORA_AGENT_APARTMENT_AUDIT_EVENT_VERSION_V1
    );
    assert_eq!(
        event.action,
        iroha_data_model::soracloud::SoraAgentApartmentActionV1::AutonomyRunExecuted
    );
    assert_eq!(&event.signer, ALICE_KEYPAIR.public_key());
    assert_eq!(event.run_id.as_deref(), Some(approved_run.run_id.as_str()));
    assert_eq!(
        event.request_id.as_deref(),
        Some(approved_run.run_id.as_str())
    );
    assert_eq!(event.result_commitment, Some(result_commitment));
    assert_eq!(event.runtime_receipt_id, None);
    assert_eq!(event.journal_artifact_hash, Some(journal_artifact_hash));
    assert_eq!(event.checkpoint_artifact_hash, None);
    assert_eq!(event.succeeded, Some(false));
    assert_eq!(event.service_name, None);
    assert_eq!(event.service_version, None);
    assert_eq!(event.handler_name, None);
    assert_eq!(
        event.reason.as_deref(),
        Some("runtime materialization failed")
    );
    assert_eq!(
        world
            .soracloud_agent_apartment_audit_events()
            .iter()
            .count(),
        4
    );
    Ok(())
}
