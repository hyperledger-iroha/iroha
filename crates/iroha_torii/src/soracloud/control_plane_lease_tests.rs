fn fixture_control_plane_service_lease(
    service_version: &str,
    validator_seed: u8,
) -> SoraServiceLeaseStateV1 {
    let validator_public_key = checked_test_keypair(validator_seed).public_key().clone();
    let validator_account_id = AccountId::new(validator_public_key.clone());
    let validator_peer_id = iroha_model_base::peer::PeerId::from(validator_public_key).to_string();
    SoraServiceLeaseStateV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_LEASE_STATE_VERSION_V1,
        economic_clock:
            iroha_data_model::soracloud::SoraServiceLeaseClockV1::CanonicalBlockHeight,
        status: SoraServiceLeaseStatusV1::Active,
        quota_class: "taira-open".to_owned(),
        replica_count: std::num::NonZeroU16::new(4).expect("non-zero replica count"),
        deployment_deposit: "1".parse().expect("deployment deposit quantity"),
        prepaid_runtime_balance: "50".parse().expect("prepaid runtime quantity"),
        runtime_price_per_block: "0.00025".parse().expect("runtime price quantity"),
        storage_price_per_gib_block: "0.000025".parse().expect("storage price quantity"),
        egress_price_per_mib: "0.000005".parse().expect("egress price quantity"),
        lease_started_height: 1,
        lease_expires_height: 100,
        reporting_epoch: 3,
        settled_egress_bytes: 1_024,
        egress_reporter_checkpoints: vec![
            iroha_data_model::soracloud::SoraServiceLeaseEgressCheckpointV1 {
                reporting_epoch: 3,
                assignment:
                    iroha_data_model::soracloud::SoraServiceLeaseReporterAssignmentV1 {
                        schema_version: iroha_data_model::soracloud::SORA_SERVICE_LEASE_REPORTER_ASSIGNMENT_VERSION_V1,
                        service_version: service_version.to_owned(),
                        placement: iroha_data_model::soracloud::SoraInrouReplicaPlacementV1 {
                            replica_slot: 1,
                            economic_clock: iroha_data_model::soracloud::SoraServiceLeaseClockV1::CanonicalBlockHeight,
                            lease_started_height: 1,
                            placement_incarnation: Hash::new(b"control-plane-lease-placement"),
                            host_availability: iroha_data_model::soracloud::SoraInrouReplicaHostAvailabilityV1::Available,
                            validator_account_id,
                            peer_id: validator_peer_id,
                            selected_guest_isa:
                                iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664,
                        },
                        placement_reconciled_at_ms: 1,
                    },
                accounted_egress_bytes: 256,
                last_updated_height: 1,
                finalize_reporter: false,
            },
        ],
        accounted_egress_bytes: 1_280,
        last_status_reason: None,
    }
}

#[test]
fn control_plane_snapshot_projects_full_hosted_service_lease() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let mut world = World::default();
    let bundle = fixture_hosted_http_inrou_bundle("2026.08.0");
    let service_name = bundle.service.service_name.clone();
    let lease = fixture_control_plane_service_lease(&bundle.service.service_version, 0x74);
    lease.validate()?;
    insert_revision(&mut world, &bundle, service_name.to_string());
    let mut deployment = fixture_service_deployment(&bundle);
    deployment.service_lease = Some(lease.clone());
    deployment.lease_volume_states = fixture_service_lease_volume_states(&bundle, Some(&lease));
    deployment.validate()?;
    iroha_core::soracloud_runtime::validate_soracloud_deployment_lease_volume_bindings(
        &deployment,
        &bundle,
    )
    .map_err(eyre::Report::msg)?;
    let accounted_storage_bytes = deployment.accounted_storage_bytes()?;
    let mut invalid_deployment = deployment.clone();
    invalid_deployment
        .lease_volume_states
        .pop()
        .expect("hosted deployment has a lease-volume row");
    world
        .soracloud_service_deployments_mut_for_testing()
        .insert(service_name.clone(), deployment);
    let mut audit = fixture_service_deploy_audit_event(&bundle);
    audit.sequence = 9;
    audit.block_height = 9;
    audit.block_timestamp_ms = 9;
    world
        .soracloud_service_audit_events_mut_for_testing()
        .insert(audit.sequence, audit.clone());

    let mut invalid_volume_world = World::default();
    insert_revision(&mut invalid_volume_world, &bundle, service_name.to_string());
    invalid_volume_world
        .soracloud_service_deployments_mut_for_testing()
        .insert(service_name.clone(), invalid_deployment);
    invalid_volume_world
        .soracloud_service_audit_events_mut_for_testing()
        .insert(audit.sequence, audit);
    let mut intact_bundle = fixture_bundle("1.0.0");
    intact_bundle.service.service_name = "intact_portal".parse().expect("service name");
    let intact_name = intact_bundle.service.service_name.clone();
    assert_ne!(intact_name, service_name);
    install_fixture_service(&mut invalid_volume_world, &intact_bundle, &intact_name);
    let intact_audit = fixture_service_deploy_audit_event(&intact_bundle);
    invalid_volume_world
        .soracloud_service_audit_events_mut_for_testing()
        .insert(intact_audit.sequence, intact_audit);

    let app = mk_app_state_for_tests_with_world(world);
    let current_height = u64::try_from(app.state.view().height()).unwrap_or(u64::MAX);
    let snapshot = control_plane_snapshot(&app, Some(service_name.as_ref()), 10)?;
    let requirements = snapshot.services[0]
        .inrou_requirements
        .as_ref()
        .expect("Inrou requirements");
    assert_eq!(requirements.block_height, current_height);
    assert_eq!(
        requirements.accounted_storage_bytes,
        accounted_storage_bytes
    );
    assert_eq!(
        requirements.placement_targets,
        bundle.service.placement_targets
    );
    assert_eq!(
        Some(&requirements.guest_platform),
        bundle.container.inrou.as_ref()
    );
    assert!(snapshot.services[0].inrou_placement.is_none());
    let projected = snapshot.services[0]
        .service_lease
        .as_ref()
        .expect("hosted service lease projection");
    assert_eq!(projected.authoritative_state.reporting_epoch, 3);
    assert_eq!(projected.authoritative_state.settled_egress_bytes, 1_024);
    assert_eq!(projected.authoritative_state.accounted_egress_bytes, 1_280);
    assert_eq!(
        projected.authoritative_state.egress_reporter_checkpoints,
        lease.egress_reporter_checkpoints
    );
    assert_eq!(projected.effective_status, SoraServiceLeaseStatusV1::Active);
    assert_eq!(
        projected.remaining_runtime_balance,
        lease.remaining_balance(current_height, accounted_storage_bytes)?
    );
    let invalid_volume_app = mk_app_state_for_tests_with_world(invalid_volume_world);
    let snapshot = control_plane_snapshot(&invalid_volume_app, None, 10)?;
    assert_eq!(
        snapshot
            .services
            .iter()
            .map(|service| service.service_name.as_str())
            .collect::<Vec<_>>(),
        [intact_name.as_ref()],
        "one inconsistent service must not hide the others"
    );
    let [error] = snapshot.service_errors.as_slice() else {
        panic!("expected one named error: {:?}", snapshot.service_errors);
    };
    assert_eq!(error.service_name, service_name.to_string());
    assert!(
        error
            .error
            .contains("invalid authoritative lease-volume state"),
        "unexpected error: {error:?}"
    );
    let snapshot = control_plane_snapshot(&invalid_volume_app, Some(service_name.as_ref()), 10)?;
    assert_eq!(
        (snapshot.services.len(), snapshot.service_errors.len()),
        (0, 1)
    );
    Ok(())
}

/// A release checks its version against this list, because recent audit events forget old ones.
#[test]
fn control_plane_snapshot_lists_every_admitted_version_of_a_service() -> Result<(), eyre::Report> {
    let mut world = iroha_core::state::World::default();
    let bundle = fixture_bundle("1.0.0");
    let service_name = bundle.service.service_name.clone();
    install_fixture_service(&mut world, &bundle, &service_name);
    let audit = fixture_service_deploy_audit_event(&bundle);
    world
        .soracloud_service_audit_events_mut_for_testing()
        .insert(audit.sequence, audit);
    let revisions = world.soracloud_service_revisions_mut_for_testing();
    for (service, version) in [
        (service_name.to_string(), "0.9.0"),
        (service_name.to_string(), "2.0.0"),
        // Neither neighbour in the table belongs to the service.
        (format!("{service_name}_next"), "3.0.0"),
        ("a_service_before".to_owned(), "4.0.0"),
    ] {
        let mut revision = bundle.clone();
        revision.service.service_name = service.parse()?;
        revision.service.service_version = version.to_owned();
        revisions.insert((service, version.to_owned()), revision);
    }
    let app = mk_app_state_for_tests_with_world(world);
    assert!(matches!(
        control_plane_snapshot(&app, None, 0),
        Err(SoracloudError {
            kind: SoracloudErrorKind::BadRequest,
            ..
        })
    ));
    // The minimum audit window must not truncate the service's revision list.
    let snapshot = control_plane_snapshot(&app, None, 1)?;
    assert_eq!(snapshot.audit_event_count, 1);
    assert_eq!(snapshot.recent_audit_events.len(), 1);
    let [service] = snapshot.services.as_slice() else {
        panic!("one service expected: {:?}", snapshot.service_errors);
    };
    assert_eq!(service.current_version, "1.0.0");
    assert_eq!(service.admitted_versions, ["0.9.0", "1.0.0", "2.0.0"]);
    Ok(())
}

#[test]
fn control_plane_snapshot_binds_audit_corruption_to_its_service() -> Result<(), eyre::Report> {
    let mut world = iroha_core::state::World::default();
    let bundle = fixture_bundle("1.0.0");
    let service_name = bundle.service.service_name.clone();
    install_fixture_service(&mut world, &bundle, &service_name);
    let audit = fixture_service_deploy_audit_event(&bundle);
    let events = world.soracloud_service_audit_events_mut_for_testing();
    for sequence in 1..=3 {
        let mut event = audit.clone();
        event.sequence = sequence;
        events.insert(sequence, event);
    }
    let mut foreign = audit.clone();
    foreign.sequence = 4;
    foreign.service_name = "other_service".parse()?;
    // The key does not match the event, and the service has no deployment.
    events.insert(5, foreign);

    let app = mk_app_state_for_tests_with_world(world);
    let snapshot = control_plane_snapshot(&app, None, 2)?;
    assert_eq!(snapshot.service_errors, []);
    assert_eq!(snapshot.audit_event_count, 4);
    assert_eq!(
        snapshot
            .recent_audit_events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        [3, 2],
        "the newest events come first and stop at the limit"
    );
    assert_eq!(
        snapshot.services[0]
            .latest_revision
            .as_ref()
            .map(|revision| revision.sequence),
        Some(3)
    );
    Ok(())
}

#[test]
fn service_config_needs_a_manager_or_a_grant_for_that_service() {
    use iroha_core::runtime::soracloud_service_permission::{Operation, activate_for_testing};
    use iroha_data_model::Registrable as _;

    let account = AccountId::new(checked_test_keypair(0x31).public_key().clone());
    let service: Name = "web_portal".parse().expect("service name");
    let other: Name = "other_service".parse().expect("service name");
    let manager = soracloud_manager_permission();
    for (permission, with_delegation, without_delegation) in [
        (None, false, false),
        (Some(Operation::Config.token(&other)), false, false),
        (Some(Operation::State.token(&service)), false, false),
        (Some(Operation::Config.token(&service)), true, false),
        (Some(Operation::Release.token(&service)), true, false),
        (Some(manager), true, true),
    ] {
        let mut world =
            iroha_core::state::World::with([], [Account::new(account.clone()).build(&account)], []);
        if let Some(permission) = permission.clone() {
            world.account_permissions_mut_for_testing().insert(
                account.clone(),
                std::collections::BTreeSet::from([permission]),
            );
        }
        // Governance installs the delegated permission. Until then a token has no meaning.
        assert_eq!(
            may_read_service_config(&world.view(), &account, &service),
            without_delegation,
            "{permission:?}"
        );
        activate_for_testing(&world).expect("activate the delegated permission");
        assert_eq!(
            may_read_service_config(&world.view(), &account, &service),
            with_delegation,
            "{permission:?}"
        );
    }
}

#[test]
fn service_secrets_need_a_manager_or_a_grant_for_that_service() {
    use iroha_core::runtime::soracloud_service_permission::{Operation, activate_for_testing};
    use iroha_data_model::Registrable as _;

    let account = AccountId::new(checked_test_keypair(0x31).public_key().clone());
    let service: Name = "web_portal".parse().expect("service name");
    let other: Name = "other_service".parse().expect("service name");
    for (permission, with_delegation, without_delegation) in [
        (None, false, false),
        (Some(Operation::Secret.token(&other)), false, false),
        (Some(Operation::Config.token(&service)), false, false),
        (Some(Operation::State.token(&service)), false, false),
        (Some(Operation::Secret.token(&service)), true, false),
        (Some(Operation::Release.token(&service)), true, false),
        (Some(soracloud_manager_permission()), true, true),
    ] {
        let mut world =
            iroha_core::state::World::with([], [Account::new(account.clone()).build(&account)], []);
        if let Some(permission) = permission.clone() {
            world.account_permissions_mut_for_testing().insert(
                account.clone(),
                std::collections::BTreeSet::from([permission]),
            );
        }
        // Governance installs the delegated permission. Until then a token has no meaning.
        assert_eq!(
            may_read_service_secrets(&world.view(), &account, &service),
            without_delegation,
            "{permission:?}"
        );
        activate_for_testing(&world).expect("activate the delegated permission");
        assert_eq!(
            may_read_service_secrets(&world.view(), &account, &service),
            with_delegation,
            "{permission:?}"
        );
    }
}

#[tokio::test]
async fn only_a_soracloud_manager_reads_agents_health_and_secrets() {
    let remote = axum::extract::ConnectInfo(std::net::SocketAddr::from(([198, 51, 100, 20], 0)));
    // Nothing is deployed. A manager learns that a named resource is absent, and any other
    // signed account gets the same refusal as for one that exists.
    for (manages, expected) in [
        (false, [StatusCode::FORBIDDEN; 5]),
        (
            true,
            [
                StatusCode::OK,
                StatusCode::NOT_FOUND,
                StatusCode::NOT_FOUND,
                StatusCode::OK,
                StatusCode::NOT_FOUND,
            ],
        ),
    ] {
        let (app, caller) = app_with_soracloud_reader(manages);
        let apartments = handle_agent_status(
            State(app.clone()),
            HeaderMap::new(),
            remote,
            caller.clone(),
            NoritoQuery(AgentStatusQuery::default()),
        )
        .await;
        let mailbox = handle_agent_mailbox_status(
            State(app.clone()),
            HeaderMap::new(),
            remote,
            caller.clone(),
            NoritoQuery(AgentMailboxStatusQuery {
                apartment_name: "ops_agent".to_owned(),
            }),
        )
        .await;
        let autonomy = handle_agent_autonomy_status(
            State(app.clone()),
            HeaderMap::new(),
            remote,
            caller.clone(),
            NoritoQuery(AgentAutonomyStatusQuery {
                apartment_name: "ops_agent".to_owned(),
            }),
        )
        .await;
        let health = handle_health_compliance_report(
            State(app.clone()),
            HeaderMap::new(),
            remote,
            caller.clone(),
            NoritoQuery(HealthComplianceReportQuery::default()),
        )
        .await;
        let secrets = handle_service_secret_status(
            State(app),
            HeaderMap::new(),
            remote,
            caller,
            NoritoQuery(ServiceSecretStatusQuery {
                service_name: "web_portal".to_owned(),
                secret_name: None,
            }),
        )
        .await;
        assert_eq!(
            [&apartments, &mailbox, &autonomy, &health, &secrets].map(|response| response.status()),
            expected,
            "manages Soracloud: {manages}"
        );
    }
}

#[test]
fn control_plane_audit_event_projects_lease_reporting_epoch_rollover() {
    let bundle = fixture_bundle("1.0.0");
    let mut event = fixture_service_deploy_audit_event(&bundle);
    event.sequence = 2;
    event.action = SoraServiceLifecycleActionV1::LeaseReportingEpochRollover;
    event.from_version = Some(event.to_version.clone());
    let reporter_account_id = AccountId::new(event.signer.clone());
    let reporter_peer_id = iroha_model_base::peer::PeerId::from(event.signer.clone()).to_string();
    let placement_incarnation = Hash::new(b"control-plane-rollover-placement");
    event.lease_usage = Some(iroha_data_model::soracloud::SoraServiceLeaseUsageAuditV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_LEASE_USAGE_AUDIT_VERSION_V1,
        reporting_epoch: 4,
        assignment: iroha_data_model::soracloud::SoraServiceLeaseReporterAssignmentV1 {
            schema_version:
                iroha_data_model::soracloud::SORA_SERVICE_LEASE_REPORTER_ASSIGNMENT_VERSION_V1,
            service_version: event.to_version.clone(),
            placement: iroha_data_model::soracloud::SoraInrouReplicaPlacementV1 {
                replica_slot: 2,
                economic_clock:
                    iroha_data_model::soracloud::SoraServiceLeaseClockV1::CanonicalBlockHeight,
                lease_started_height: 1,
                placement_incarnation,
                host_availability:
                    iroha_data_model::soracloud::SoraInrouReplicaHostAvailabilityV1::Available,
                validator_account_id: reporter_account_id.clone(),
                peer_id: reporter_peer_id,
                selected_guest_isa: iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664,
            },
            placement_reconciled_at_ms: 1,
        },
        replica_accounted_egress_bytes: 0,
        finalize_reporter: false,
    });
    event.service_lease_commitment = Some(Hash::new(b"rollover lease state"));
    event.lease_reporting_epoch_rollover = Some(SoraServiceLeaseReportingEpochRolloverV1 {
        schema_version:
            iroha_data_model::soracloud::SORA_SERVICE_LEASE_REPORTING_EPOCH_ROLLOVER_VERSION_V1,
        economic_clock: iroha_data_model::soracloud::SoraServiceLeaseClockV1::CanonicalBlockHeight,
        lease_started_height: 1,
        previous_reporting_epoch: 3,
        new_reporting_epoch: 4,
        reporter_account_id,
        active_service_version: event.to_version.clone(),
        replica_slot: 2,
        placement_incarnation,
        finalized_checkpoint_count: u32::try_from(
            iroha_data_model::soracloud::SORA_SERVICE_LEASE_MAX_EGRESS_REPORTER_CHECKPOINTS_V1,
        )
        .expect("reporter checkpoint limit fits u32"),
        settled_egress_bytes_delta: 4_096,
        settled_egress_bytes: 8_192,
    });
    event
        .validate()
        .expect("valid reporting epoch rollover event");

    let projected = audit_event_to_control_plane_audit_event(&event);
    assert_eq!(
        projected.action,
        SoracloudAction::LeaseReportingEpochRollover
    );
    assert_eq!(
        projected.lease_reporting_epoch_rollover,
        event.lease_reporting_epoch_rollover
    );
    let value = norito::json::to_value(&projected).expect("serialize control-plane audit event");
    let rollover = value
        .as_object()
        .and_then(|event| event.get("lease_reporting_epoch_rollover"))
        .and_then(norito::json::Value::as_object)
        .expect("typed reporting epoch rollover payload");
    assert_eq!(
        rollover
            .get("new_reporting_epoch")
            .and_then(norito::json::Value::as_u64),
        Some(4)
    );
    assert_eq!(
        rollover
            .get("settled_egress_bytes")
            .and_then(norito::json::Value::as_u64),
        Some(8_192)
    );
}

#[test]
fn control_plane_snapshot_serializes_authoritative_lease_accounting() {
    let mut authoritative_state = fixture_control_plane_service_lease("1.0.0", 0x73);
    authoritative_state.prepaid_runtime_balance =
        "340282366920938463463374607431768211456.0000000001"
            .parse()
            .expect("wide exact prepaid quantity");
    authoritative_state.reporting_epoch = 7;
    authoritative_state.settled_egress_bytes = 2_048;
    authoritative_state.egress_reporter_checkpoints[0].reporting_epoch = 7;
    authoritative_state.egress_reporter_checkpoints[0].accounted_egress_bytes = 512;
    authoritative_state.accounted_egress_bytes = 2_560;
    let snapshot = ControlPlaneServiceSnapshot {
        inrou_readiness: None,
        inrou_requirements: None,
        inrou_placement: None,
        service_name: "web_portal".to_owned(),
        current_version: "1.0.0".to_owned(),
        admitted_versions: vec!["1.0.0".to_owned()],
        revision_count: 1,
        config_generation: 0,
        secret_generation: 0,
        config_entry_count: 0,
        secret_entry_count: 0,
        service_lease: Some(ControlPlaneServiceLeaseSnapshot {
            authoritative_state,
            effective_status: SoraServiceLeaseStatusV1::Active,
            remaining_runtime_balance: "0.0000000000000000000000000001"
                .parse()
                .expect("scale-28 remaining quantity"),
        }),
        public_discovery_content_cid: None,
        public_discovery_url: None,
        public_discovery_cid_host_url: None,
        latest_revision: None,
        active_rollout: None,
        last_rollout: None,
    };
    let value = norito::json::to_value(&snapshot).expect("serialize control-plane snapshot");
    let object = value.as_object().expect("control-plane snapshot object");
    for field in ["inrou_requirements", "inrou_readiness", "inrou_placement"] {
        assert_eq!(
            object.get(field),
            Some(&norito::json::Value::Null),
            "{field}"
        );
    }
    let lease = object["service_lease"]
        .as_object()
        .expect("typed service lease snapshot");
    let state = lease["authoritative_state"]
        .as_object()
        .expect("authoritative service lease state");
    assert!(object["active_rollout"].is_null());
    assert!(object["last_rollout"].is_null());
    assert_eq!(
        state["prepaid_runtime_balance"].as_str(),
        Some("340282366920938463463374607431768211456.0000000001")
    );
    assert_eq!(state["reporting_epoch"].as_u64(), Some(7));
    assert_eq!(state["settled_egress_bytes"].as_u64(), Some(2_048));
    assert_eq!(state["accounted_egress_bytes"].as_u64(), Some(2_560));
    assert_eq!(
        state["egress_reporter_checkpoints"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        lease["remaining_runtime_balance"].as_str(),
        Some("0.0000000000000000000000000001")
    );
    for retired in [
        "quota_class",
        "service_lease_status",
        "lease_expires_height",
        "prepaid_runtime_balance",
        "remaining_runtime_balance",
        "prepaid_runtime_balance_nanos",
        "remaining_runtime_balance_nanos",
    ] {
        assert!(
            !object.contains_key(retired),
            "retired flattened field {retired}"
        );
    }

    // A partial reservation is useful to the scheduler even without any readiness evidence.
    let slot = snapshot
        .service_lease
        .as_ref()
        .unwrap()
        .authoritative_state
        .egress_reporter_checkpoints[0]
        .assignment
        .placement
        .clone();
    let placement = SoraInrouServicePlacementRecordV1 {
        schema_version: iroha_data_model::soracloud::SORA_INROU_SERVICE_PLACEMENT_RECORD_VERSION_V1,
        service_name: snapshot.service_name.parse().unwrap(),
        service_version: snapshot.current_version.clone(),
        desired_replica_count: 4,
        eligible_validator_count: 1,
        placements: vec![slot],
        reconciled_at_ms: 1,
        last_error: Some("three slots unassigned".to_owned()),
    };
    placement.validate().expect("partial reservation");
    let reserved = ControlPlaneServiceSnapshot {
        inrou_placement: Some(placement.clone()),
        ..snapshot
    };
    let wire = norito::json::to_vec(&reserved).expect("encode reserved slots");
    let decoded: ControlPlaneServiceSnapshot =
        norito::json::from_slice(&wire).expect("decode reserved slots");
    assert_eq!(decoded.inrou_placement, Some(placement));
    assert!(decoded.inrou_readiness.is_none());
}

#[tokio::test]
async fn status_shows_sensitive_fields_only_to_a_soracloud_manager() {
    use http_body_util::BodyExt as _;
    use iroha_data_model::soracloud::{SoraServiceConfigMutationV1, SoraServiceSecretMutationV1};

    let mut bundle = fixture_bundle("1.0.0");
    bundle.container.required_secret_names = vec!["db/required-password".to_owned()];
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    let service_name = bundle.service.service_name.clone();

    let deploy = fixture_service_deploy_audit_event(&bundle);
    let event = |sequence, action| {
        let mut event = deploy.clone();
        event.sequence = sequence;
        event.block_height = sequence;
        event.block_timestamp_ms = sequence;
        event.action = action;
        event
    };
    let mut config = event(2, SoraServiceLifecycleActionV1::ConfigMutation);
    let value = norito::json!("midnight-blue");
    config.config_mutations = vec![SoraServiceConfigMutationV1::Upsert(
        SoraServiceConfigEntryV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
            config_name: "ui/theme".to_owned(),
            value_hash: Hash::new(norito::json::to_vec(&value).expect("config value encodes")),
            value_json: Json::from(value),
            last_update_sequence: 2,
        },
    )];
    let mut secret = event(3, SoraServiceLifecycleActionV1::SecretMutation);
    secret.secret_mutations = vec![SoraServiceSecretMutationV1::Delete(
        "db/retired-password".to_owned(),
    )];
    let policy = fixture_decryption_authority_policy();
    let mut decryption = event(4, SoraServiceLifecycleActionV1::DecryptionRequest);
    decryption.governance_tx_hash = Some(Hash::new(b"governed-decryption"));
    decryption.binding_name = Some("patient_records".parse().expect("binding name"));
    decryption.state_key = Some("/state/health/patient-2".to_owned());
    decryption.policy_name = Some(policy.policy_name.clone());
    decryption.policy_snapshot_hash = Some(Hash::new(Encode::encode(&policy)));
    decryption.jurisdiction_tag = Some(policy.jurisdiction_tag);
    decryption.break_glass = Some(true);
    decryption.break_glass_reason = Some("ward lost its key".to_owned());

    for manages in [false, true] {
        let (mut world, caller) = world_with_soracloud_reader(manages);
        install_fixture_service(&mut world, &bundle, &service_name);
        for event in [&deploy, &config, &secret, &decryption] {
            event.validate().expect("the ledger accepts the event");
            world
                .soracloud_service_audit_events_mut_for_testing()
                .insert(event.sequence, event.clone());
        }
        let response = crate::handler_soracloud_status(
            State(crate::tests_runtime_handlers::mk_native_app_state_for_tests_with_world(world)),
            HeaderMap::new(),
            axum::extract::ConnectInfo(std::net::SocketAddr::from(([198, 51, 100, 20], 0))),
            caller,
            None,
        )
        .await
        .expect("any signed account reads the status");
        assert_eq!(response.status(), StatusCode::OK);
        let body = response
            .into_body()
            .collect()
            .await
            .expect("status body")
            .to_bytes();
        let text = std::str::from_utf8(&body).expect("status is text");
        for sensitive in [
            "midnight-blue",
            "ui/theme",
            "db/required-password",
            "db/retired-password",
            "/state/health/patient-2",
            "ward lost its key",
        ] {
            assert_eq!(
                text.contains(sensitive),
                manages,
                "`{sensitive}` shown to an account that manages Soracloud: {manages}"
            );
        }

        let status: norito::json::Value = norito::json::from_slice(&body).expect("status JSON");
        let control_plane = &status["control_plane"];
        assert_eq!(
            control_plane["sensitive_fields_hidden"].as_bool(),
            Some(!manages)
        );
        // The rest stays open to every signed account.
        assert_eq!(
            control_plane["service_errors"].as_array().map(Vec::len),
            Some(0)
        );
        assert_eq!(control_plane["audit_event_count"].as_u64(), Some(4));
        assert_eq!(
            control_plane["services"][0]["service_name"].as_str(),
            Some(service_name.as_ref())
        );
        let latest = &control_plane["recent_audit_events"][0];
        assert_eq!(latest["sequence"].as_u64(), Some(4));
        assert_eq!(latest["binding_name"].as_str(), Some("patient_records"));
        assert_eq!(latest["break_glass"].as_bool(), Some(true));
    }
}
