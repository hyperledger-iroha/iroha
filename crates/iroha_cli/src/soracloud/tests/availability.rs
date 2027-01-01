//! Publication checks use the same signed guest images and lease-bound placements as Torii.
use super::*;
use iroha::data_model::soracloud::{
    SORA_INROU_SERVICE_PLACEMENT_RECORD_VERSION_V1, SoraInrouReplicaHostAvailabilityV1,
    SoraInrouReplicaPlacementV1, SoraServiceLeaseClockV1,
};

fn roster(hosts: &[SoraInrouHostCapabilityRecordV1]) -> BTreeSet<SoraInrouPlacementTargetV1> {
    hosts
        .iter()
        .map(|host| SoraInrouPlacementTargetV1 {
            validator_account_id: host.validator_account_id.clone(),
            peer_id: host.peer_id.clone(),
        })
        .collect()
}

pub(super) fn mock_placement(
    name: &Name,
    version: &str,
    lease: &SoraServiceLeaseStateV1,
) -> SoraInrouServicePlacementRecordV1 {
    let hosts = mock_active_inrou_hosts();
    SoraInrouServicePlacementRecordV1 {
        schema_version: SORA_INROU_SERVICE_PLACEMENT_RECORD_VERSION_V1,
        service_name: name.clone(),
        service_version: version.to_owned(),
        desired_replica_count: lease.replica_count.get(),
        eligible_validator_count: u32::try_from(hosts.len()).unwrap(),
        reconciled_at_ms: 100_000,
        last_error: None,
        placements: (1..=lease.replica_count.get())
            .zip(&hosts)
            .map(|(replica_slot, host)| SoraInrouReplicaPlacementV1 {
                replica_slot,
                economic_clock: SoraServiceLeaseClockV1::CanonicalBlockHeight,
                lease_started_height: lease.lease_started_height,
                placement_incarnation: Hash::new(replica_slot.to_be_bytes()),
                host_availability: SoraInrouReplicaHostAvailabilityV1::Available,
                validator_account_id: host.validator_account_id.clone(),
                peer_id: host.peer_id.clone(),
                selected_guest_isa: SoraInrouGuestIsaV1::X8664,
            })
            .collect(),
    }
}

pub(super) fn advertise_fixture(
    workspace: &Path,
    key: &KeyPair,
    status: &mut Value,
) -> SoraDeploymentBundleV1 {
    let (manifests, images) = if workspace.join("app_manifest.json").is_file() {
        let live = workspace.join("services/live");
        (live.clone(), live)
    } else {
        (workspace.to_owned(), workspace.join("http-service"))
    };
    let mut source = UnpublishedDeploymentBundleV1 {
        container: load_json(&manifests.join("container_manifest.json")).unwrap(),
        service: load_json(&manifests.join("service_manifest.json")).unwrap(),
    };
    let mut hosts = mock_active_inrou_hosts();
    source.service.placement_targets = roster(&hosts);
    let (_, guests, _) = prepare_inrou_guest_image_artifacts(
        Some(&images),
        &source,
        None,
        key,
        SorafsReleaseIdentityV1::new(test_sorafs_retention_epoch()),
    )
    .unwrap();
    for host in &mut hosts {
        host.trusted_guest_artifact = guests[&SoraInrouGuestIsaV1::X8664].clone();
    }
    let bundle = source.into_admitted(guests).unwrap();
    *status
        .pointer_mut("/control_plane/active_inrou_hosts")
        .unwrap() = json::to_value(&hosts).unwrap();
    for entry in status
        .pointer_mut("/control_plane/services")
        .unwrap()
        .as_array_mut()
        .unwrap()
    {
        if entry.get("service_name").and_then(Value::as_str)
            != Some(bundle.service.service_name.as_ref())
        {
            continue;
        }
        let lease = iroha_core::smartcontracts::isi::soracloud::project_http_service_lease_state(
            &bundle, None, 1, false,
        )
        .unwrap()
        .unwrap();
        let requirements = InrouRequirements {
            placement_targets: bundle.service.placement_targets.clone(),
            guest_platform: bundle.container.inrou.clone().unwrap(),
            block_height: lease.lease_started_height,
            accounted_storage_bytes: bundle
                .service
                .lease_volumes
                .iter()
                .map(|volume| volume.max_total_bytes.get() * u64::from(lease.replica_count.get()))
                .sum(),
        };
        let entry = entry.as_object_mut().unwrap();
        entry.insert(
            "service_lease".to_owned(),
            json::to_value(&ServiceLeaseStatusOutput {
                effective_status: lease.status,
                remaining_runtime_balance: lease.prepaid_runtime_balance.clone(),
                authoritative_state: lease,
            })
            .unwrap(),
        );
        entry.insert(
            "inrou_requirements".to_owned(),
            json::to_value(&requirements).unwrap(),
        );
    }
    bundle
}

#[test]
fn availability_accounts_for_guest_trust_vmm_overhead_storage_and_spares() {
    let mut bundle = canonical_taira_inrou_bundle_fixture();
    let (_, mut snapshot) =
        decode_network_control_plane_snapshot(&mock_control_plane_status_payload(&[])).unwrap();
    let targets = roster(&snapshot.active_inrou_hosts);
    bundle.service.placement_targets = targets.clone();
    bundle.service.replicas = NonZeroU16::new(1).unwrap();
    bundle.container.resources.cpu_millis = NonZeroU32::new(1_000).unwrap();
    bundle.container.resources.memory_bytes = NonZeroU64::new(512 * 1024 * 1024).unwrap();
    // Exercise ISA exclusion independently of which native guest Taira publishes.
    let images = &bundle.container.inrou.as_ref().unwrap().guest_images;
    assert_eq!(images.len(), 1);
    let (&isa, image) = images.first_key_value().unwrap();
    let other_isa = match isa {
        SoraInrouGuestIsaV1::X8664 => SoraInrouGuestIsaV1::Aarch64,
        SoraInrouGuestIsaV1::Aarch64 => SoraInrouGuestIsaV1::X8664,
    };
    for host in &mut snapshot.active_inrou_hosts {
        host.supported_guest_isas = BTreeSet::from([other_isa]);
    }
    let request = [(&bundle, &SoraServiceMutationPreconditionV1::ServiceAbsent)];
    let check = |snapshot: &NetworkControlPlaneSnapshotV1| {
        availability::preflight(availability::Stage::Publish, &targets, snapshot, request)
    };
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("no guest image for host ISA")
    );
    let host = &mut snapshot.active_inrou_hosts[0];
    host.supported_guest_isas = BTreeSet::from([isa]);
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("guest artifact differs")
    );
    let host = &mut snapshot.active_inrou_hosts[0];
    host.trusted_guest_artifact = image.published_artifact.clone();
    let resources = bundle.container.resources;
    let cpu = u32::try_from(resources.checked_inrou_host_cpu_millis().unwrap()).unwrap();
    let memory = resources.checked_inrou_host_memory_bytes().unwrap();
    let storage = resources.ephemeral_storage_bytes.get()
        + bundle
            .service
            .lease_volumes
            .iter()
            .map(|volume| volume.max_total_bytes.get())
            .sum::<u64>();
    host.max_cpu_millis = cpu - 1;
    host.max_memory_bytes = memory - 1;
    host.max_storage_bytes = storage - 1;
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("CPU including VMM")
    );
    snapshot.active_inrou_hosts[0].max_cpu_millis = cpu;
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("memory including VMM")
    );
    snapshot.active_inrou_hosts[0].max_memory_bytes = memory;
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("volume storage")
    );
    snapshot.active_inrou_hosts[0].max_storage_bytes = storage;
    check(&snapshot).expect("only one host must fit this one-replica candidate");
    let mut other = bundle.clone();
    other.service.service_name = "another".parse().unwrap();
    let second = (&other, &SoraServiceMutationPreconditionV1::ServiceAbsent);
    let error = availability::preflight(
        availability::Stage::Publish,
        &targets,
        &snapshot,
        [request[0], second],
    )
    .unwrap_err();
    assert!(error.to_string().contains("reserved by"));
    snapshot.active_inrou_hosts[1].advertised_at_ms = 100_000;
    snapshot.active_inrou_hosts[1].heartbeat_expires_at_ms = 100_001;
    assert!(
        check(&snapshot)
            .unwrap_err()
            .to_string()
            .contains("heartbeat expired")
    );
}

#[test]
fn availability_requires_exact_current_slots_and_allows_recovering_hosts() {
    let (dir, _) = service_fixture("inrou_availability_upgrade", InitTemplate::HttpService);
    prepare_http_service_bundle(&dir, "upgrade");
    let mut status =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let bundle = advertise_fixture(&dir, &soracloud_fixture_key_pair(0x3F), &mut status);
    let targets = &bundle.service.placement_targets;
    let expected = derive_service_mutation_precondition(
        &status,
        "echo_console",
        &bundle.service.service_version,
        MutationMode::Upgrade,
        "test",
    )
    .unwrap();
    let (_, mut snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let check = |s: &NetworkControlPlaneSnapshotV1| {
        availability::preflight(
            availability::Stage::Publish,
            targets,
            s,
            [(&bundle, &expected)],
        )
    };
    let mut changed = snapshot.clone();
    changed.services[0].config_generation += 1;
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("generation changed")
    );
    for coordinate in 0..5 {
        let mut changed = snapshot.clone();
        let revision = changed.services[0].latest_revision.as_mut().unwrap();
        match coordinate {
            0 => revision.route_host = Some("changed.example".into()),
            1 => revision.route_path_prefix = Some("/elsewhere".into()),
            2 => revision.route_service_port = Some(49_887),
            3 => revision.route_visibility = None,
            4 => revision.route_tls_mode = None,
            _ => unreachable!(),
        }
        let error = check(&changed).unwrap_err();
        let expected = if coordinate < 3 {
            "cannot change route identity"
        } else {
            "unknown deployed route"
        };
        assert!(error.to_string().contains(expected), "{error}");
    }
    let mut changed = snapshot.clone();
    changed.services[0].inrou_requirements = None;
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("scheduling requirements")
    );
    let mut changed = snapshot.clone();
    let requirements = changed.services[0].inrou_requirements.as_mut().unwrap();
    // An unassigned spare still belongs to the immutable placement authority.
    requirements
        .placement_targets
        .extend(test_inrou_placement_targets(1));
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("placement-target allowlist")
    );
    let mut changed = snapshot.clone();
    let requirements = changed.services[0].inrou_requirements.as_mut().unwrap();
    requirements
        .guest_platform
        .guest_images
        .get_mut(&SoraInrouGuestIsaV1::X8664)
        .unwrap()
        .kernel_image_path = "other/kernel.img".to_owned();
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("guest-platform manifest")
    );
    let mut occupied = bundle.clone();
    occupied.service.service_name = "another".parse().unwrap();
    occupied.service.replicas = NonZeroU16::new(u16::try_from(targets.len()).unwrap()).unwrap();
    let deploy = [(&occupied, &SoraServiceMutationPreconditionV1::ServiceAbsent)];
    let service = &mut snapshot.services[0];
    let report = service.inrou_readiness.as_mut().unwrap();
    report.ready = false;
    report.healthy_replicas = 0;
    let slot = &mut service.inrou_placement.as_mut().unwrap().placements[0];
    slot.host_availability = SoraInrouReplicaHostAvailabilityV1::Unavailable;
    check(&snapshot).expect("current advert supports the candidate despite prior unavailability");
    let err = availability::preflight(availability::Stage::Publish, targets, &snapshot, deploy)
        .unwrap_err();
    assert!(err.to_string().contains("reserved by `echo_console`"));
    let mut changed = snapshot.clone();
    let record = changed.services[0].inrou_placement.as_mut().unwrap();
    record.placements[0].lease_started_height += 1;
    assert!(changed.services[0].validate_inrou_readiness().is_err());
    let mut changed = snapshot.clone();
    changed.services[0]
        .inrou_placement
        .as_mut()
        .unwrap()
        .placements[0]
        .peer_id = snapshot.active_inrou_hosts[1].peer_id.clone();
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("exact qualified host")
    );
    let mut changed = snapshot.clone();
    changed.services[0]
        .inrou_placement
        .as_mut()
        .unwrap()
        .placements
        .pop();
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("assigned slots")
    );
    let mut changed = snapshot.clone();
    changed.active_inrou_hosts[0].supported_guest_isas =
        BTreeSet::from([SoraInrouGuestIsaV1::Aarch64]);
    assert!(
        check(&changed)
            .unwrap_err()
            .to_string()
            .contains("assigned guest ISA")
    );
    snapshot.active_inrou_hosts[0].trusted_guest_artifact = sample_published_inrou_artifact(0xBB);
    let error = check(&snapshot).unwrap_err().to_string();
    assert!(
        error.contains("slot 1") && error.contains("guest artifact differs"),
        "{error}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn availability_projects_competing_leases_at_the_earliest_inclusion_height() {
    let (dir, _) = service_fixture("inrou_availability_expiry", InitTemplate::HttpService);
    prepare_http_service_bundle(&dir, "upgrade");
    let mut status =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let original = advertise_fixture(&dir, &soracloud_fixture_key_pair(0x3F), &mut status);
    let (_, snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let targets = &original.service.placement_targets;
    let mut candidate = original.clone();
    candidate.service.service_name = "zzz".parse().unwrap();
    candidate.service.replicas = NonZeroU16::new(u16::try_from(targets.len()).unwrap()).unwrap();
    let check = |s: &NetworkControlPlaneSnapshotV1, bundle: &SoraDeploymentBundleV1| {
        availability::preflight(
            availability::Stage::Publish,
            targets,
            s,
            [(bundle, &SoraServiceMutationPreconditionV1::ServiceAbsent)],
        )
    };
    for (placed, status) in [
        (false, SoraServiceLeaseStatusV1::Active),
        (true, SoraServiceLeaseStatusV1::Active),
        (true, SoraServiceLeaseStatusV1::Exhausted),
    ] {
        let mut view = snapshot.clone();
        let service = &mut view.services[0];
        if !placed {
            service.inrou_placement = None;
        }
        let report = service.inrou_readiness.as_mut().unwrap();
        report.ready = false;
        report.healthy_replicas = 0;
        let lease = service.service_lease.as_mut().unwrap();
        lease.authoritative_state.status = status;
        lease.effective_status = status;
        let expiry = lease.authoritative_state.lease_expires_height;
        service.inrou_requirements.as_mut().unwrap().block_height = expiry - 2;
        service.validate_inrou_readiness().unwrap();
        let error = check(&view, &candidate).unwrap_err();
        assert!(
            error.to_string().contains("reserved by `echo_console`"),
            "{error}"
        );
        view.services[0]
            .inrou_requirements
            .as_mut()
            .unwrap()
            .block_height = expiry - 1;
        check(&view, &candidate).expect("expiry frees capacity at the next block");
        let error = check(&view, &original).unwrap_err();
        assert!(error.to_string().contains("no longer absent"), "{error}");
    }
    let mut mixed = snapshot.clone();
    let mut waiting = mixed.services[0].clone();
    waiting.service_name = "another".to_owned();
    waiting.inrou_placement = None;
    waiting.inrou_requirements.as_mut().unwrap().block_height += 1;
    mixed.services.push(waiting);
    let error = check(&mixed, &candidate).unwrap_err();
    assert!(
        error.to_string().contains("different snapshot height"),
        "{error}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn availability_reconciles_unfilled_services_in_name_order_after_each_request() {
    let (dir, _) = service_fixture("inrou_availability_competition", InitTemplate::HttpService);
    prepare_http_service_bundle(&dir, "upgrade");
    let mut status =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let mut candidate = advertise_fixture(&dir, &soracloud_fixture_key_pair(0x3F), &mut status);
    let (_, mut snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let waiting = &mut snapshot.services[0];
    waiting.inrou_placement = None;
    let report = waiting.inrou_readiness.as_mut().unwrap();
    report.ready = false;
    report.healthy_replicas = 0;
    waiting.validate_inrou_readiness().unwrap();
    let targets = candidate.service.placement_targets.clone();
    let absent = SoraServiceMutationPreconditionV1::ServiceAbsent;
    candidate.service.replicas = NonZeroU16::new(3).unwrap();
    candidate.service.service_name = "zzz".parse().unwrap();
    let check = |s: &NetworkControlPlaneSnapshotV1, bundle: &SoraDeploymentBundleV1| {
        availability::preflight(
            availability::Stage::Publish,
            &targets,
            s,
            [(bundle, &absent)],
        )
    };
    let error = check(&snapshot, &candidate).unwrap_err();
    assert!(
        error.to_string().contains("reserved by `echo_console`"),
        "{error}"
    );
    let mut inactive = snapshot.clone();
    let lease = inactive.services[0].service_lease.as_mut().unwrap();
    lease.effective_status = SoraServiceLeaseStatusV1::Exhausted;
    lease.authoritative_state.status = SoraServiceLeaseStatusV1::Exhausted;
    check(&inactive, &candidate).expect("an exhausted service cannot claim missing slots");
    let mut too_large = snapshot.clone();
    too_large.services[0]
        .latest_revision
        .as_mut()
        .unwrap()
        .cpu_millis = snapshot.active_inrou_hosts[0].max_cpu_millis;
    check(&too_large, &candidate).expect("waiting service no longer fits after VMM overhead");

    candidate.service.service_name = "aaa".parse().unwrap();
    check(&snapshot, &candidate).expect("a lexically earlier deploy takes priority");
    candidate.service.replicas = NonZeroU16::new(1).unwrap();
    let mut second = candidate.clone();
    second.service.service_name = "bbb".parse().unwrap();
    second.service.replicas = NonZeroU16::new(2).unwrap();
    let requests = [(&candidate, &absent), (&second, &absent)];
    let error =
        availability::preflight(availability::Stage::Publish, &targets, &snapshot, requests)
            .unwrap_err();
    assert!(error.to_string().contains("deployment `bbb`"), "{error}");
    assert!(
        error.to_string().contains("reserved by `echo_console`"),
        "{error}"
    );
    availability::preflight(availability::Stage::Publish, &targets, &inactive, requests)
        .expect("both requests fit without competition");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn app_preseed_counts_all_inrou_slots_in_one_roster() {
    let mut first = canonical_taira_inrou_source_fixture();
    first.service.replicas = NonZeroU16::new(2).unwrap();
    let mut second = first.clone();
    second.service.service_name = "another".parse().unwrap();
    assert_eq!(
        required_inrou_preseed_store_count([&first]).unwrap(),
        Some(3)
    );
    assert_eq!(
        required_inrou_preseed_store_count([&first, &second]).unwrap(),
        Some(4)
    );
    second.service.replicas = NonZeroU16::new(3).unwrap();
    let error = required_inrou_preseed_store_count([&first, &second]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("needs 5 distinct validator hosts"),
        "{error}"
    );
    second.service.execution_plane = SoraServiceExecutionPlaneV1::DeterministicService;
    assert_eq!(
        required_inrou_preseed_store_count([&first, &second]).unwrap(),
        Some(3)
    );
    assert_eq!(required_inrou_preseed_store_count([&second]).unwrap(), None);
}

#[test]
fn deploy_rechecks_eligibility_before_pinning_and_before_submission() {
    let token = token_file("token");
    let (dir, _) = service_fixture("inrou_availability_before_pins", InitTemplate::HttpService);
    let bundle_file = prepare_http_service_bundle(&dir, "deploy");
    let key = soracloud_fixture_key_pair(0x20);
    let authority = AccountId::new(key.public_key().clone());
    install_mock_submission_config(&authority, &key);
    let receipt = qualify_test_inrou_service(&dir, &bundle_file, &key, "deploy", None);
    let invalid = mock_control_plane_status_payload(&[]);
    let mut valid = invalid.clone();
    advertise_fixture(&dir, &key, &mut valid);
    let status_path = "/v1/soracloud/status";
    let pin_path = "/v1/sorafs/pin/register";
    for fail_after_pin in [false, true] {
        let initial = if fail_after_pin { &valid } else { &invalid };
        let server = MockHttpServer::start_with_mutation_transition(
            BTreeMap::from([
                (
                    pin_path.to_owned(),
                    MockHttpResponse::json(br#"{"ok":true}"#.to_vec()),
                ),
                (
                    status_path.to_owned(),
                    MockHttpResponse::json(json::to_vec(&invalid).unwrap()),
                ),
            ]),
            BTreeMap::from([(
                status_path.to_owned(),
                MockHttpResponse::json(json::to_vec(initial).unwrap()),
            )]),
            Some(pin_path.to_owned()),
        );
        let error = ServiceReleaseArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            bundle_file: bundle_file.clone(),
            sorafs_retention_epoch: test_sorafs_retention_epoch(),
            initial_configs: None,
            initial_secrets: None,
            inrou_preseed_receipt: Some(receipt.clone()),
            receipt_out: None,
            inrou_host_receipts: Vec::new(),
            torii_url: Some(server.base_url.clone()),
            api_token_file: Some(token.path.clone()),
            timeout_secs: 5,
        }
        .run(MutationMode::Deploy, &authority, &key)
        .unwrap_err();
        assert!(
            error.to_string().contains("guest artifact differs"),
            "{error:?}"
        );
        let requests = server.requests();
        assert_eq!(
            requests.iter().any(|request| request.path == pin_path),
            fail_after_pin
        );
        assert!(
            !requests
                .iter()
                .any(|request| request.path == "/v1/soracloud/deploy")
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
